//! [`Demuxer`]: an FLV file as it arrives, the header and then `PreviousTagSize`
//! and a tag, again and again. It takes reads of any size and hands each tag to
//! the [`TagDemuxer`], which knows what the tag says.
//!
//! A frame is a slice of the read it arrived in when its tag lies whole in one
//! read; only a tag cut across reads is put together first, in a buffer that
//! grows with the bytes that have arrived, never with the size a header
//! declares. A tag over the limit is passed over as it arrives.

use std::time::Instant;

use bytes::{Bytes, BytesMut};

use crate::error::FlvError;
use crate::events::{Counters, Event, Limits};
use crate::header::{FILE_HEADER_LEN, FileHeader, PREVIOUS_SIZE_LEN, TAG_HEADER_LEN, TagHeader};
use crate::reader::TagDemuxer;

#[derive(Debug, Clone, Copy)]
enum State {
    Header,
    /// The rest of a header longer than nine bytes.
    Extra(usize),
    PreviousSize,
    Tag,
    Body(TagHeader),
    /// The body of a tag that is not read.
    Discard(usize),
}

/// Reads an FLV byte stream into tracks and frames.
#[derive(Debug)]
pub struct Demuxer {
    tags: TagDemuxer,
    state: State,
    /// The bytes of the piece being read, when it spans reads.
    held: BytesMut,
    /// What the next `PreviousTagSize` should say.
    previous: u32,
}

impl Demuxer {
    /// A reader with these bounds.
    pub fn new(limits: Limits) -> Self {
        Self { tags: TagDemuxer::new(limits), state: State::Header, held: BytesMut::new(), previous: 0 }
    }

    /// What the counters say so far.
    pub fn counters(&self) -> &Counters {
        self.tags.counters()
    }

    /// The tracks found so far, in the order of their indexes.
    pub fn tracks(&self) -> &[oxrtc_core::TrackInfo] {
        self.tags.tracks()
    }

    /// Bytes held of a tag that has not wholly arrived.
    pub fn buffered(&self) -> usize {
        self.held.len()
    }

    /// When the probe gives up waiting for a track: the instant to call
    /// [`Demuxer::tick`] at.
    pub fn deadline(&self) -> Option<Instant> {
        self.tags.deadline()
    }

    /// Lets the probe notice that it has waited long enough.
    pub fn tick(&mut self, now: Instant, out: &mut Vec<Event>) -> Result<(), FlvError> {
        self.tags.tick(now, out)
    }

    /// Takes the next bytes of the stream, however many there are.
    pub fn push(&mut self, now: Instant, mut input: Bytes, out: &mut Vec<Event>) -> Result<(), FlvError> {
        if let Some(error) = self.tags.failure() {
            return Err(error);
        }
        loop {
            match self.state {
                State::Header => {
                    let Some(bytes) = self.take(FILE_HEADER_LEN, &mut input) else { break };
                    let Some(bytes) = bytes.first_chunk::<FILE_HEADER_LEN>() else { break };
                    let header = FileHeader::parse(bytes, self.tags.limits().max_header_offset)
                        .map_err(|error| self.tags.fail(error))?;
                    self.tags.flag(header.video, header.audio);
                    let extra = usize::try_from(header.data_offset).unwrap_or(usize::MAX);
                    self.state = State::Extra(extra.saturating_sub(FILE_HEADER_LEN));
                }
                State::Extra(left) => {
                    let Some(left) = self.pass(left, &mut input, State::Extra) else { break };
                    self.state = left;
                }
                State::PreviousSize => {
                    let Some(bytes) = self.take(PREVIOUS_SIZE_LEN, &mut input) else { break };
                    let said = bytes.first_chunk::<4>().copied().map(u32::from_be_bytes);
                    if said != Some(self.previous) {
                        self.tags.previous_size_mismatch();
                    }
                    self.state = State::Tag;
                }
                State::Tag => {
                    let Some(bytes) = self.take(TAG_HEADER_LEN, &mut input) else { break };
                    let Some(bytes) = bytes.first_chunk::<TAG_HEADER_LEN>() else { break };
                    let tag = TagHeader::parse(bytes);
                    let size = usize::try_from(tag.size).unwrap_or(usize::MAX);
                    self.previous = tag.size.saturating_add(TAG_HEADER_LEN as u32);
                    self.state = if tag.filtered() || tag.kind().is_none() {
                        // Counted by the tag reader, which needs no body for it.
                        self.tags.push_tag(now, tag.tag_type, tag.timestamp, Bytes::new(), out)?;
                        State::Discard(size)
                    } else if size > self.tags.limits().max_tag_bytes {
                        self.tags.skipped_oversize();
                        State::Discard(size)
                    } else {
                        State::Body(tag)
                    };
                }
                State::Body(tag) => {
                    let size = usize::try_from(tag.size).unwrap_or(usize::MAX);
                    let Some(body) = self.take(size, &mut input) else { break };
                    self.state = State::PreviousSize;
                    self.tags.push_tag(now, tag.tag_type, tag.timestamp, body, out)?;
                }
                State::Discard(left) => {
                    let Some(next) = self.pass(left, &mut input, State::Discard) else { break };
                    self.state = next;
                }
            }
        }
        // The probe's wait also ends on a read that completes no tag.
        self.tags.tick(now, out)
    }

    /// The stream ended.
    pub fn finish(&mut self, out: &mut Vec<Event>) -> Result<(), FlvError> {
        if let Some(error) = self.tags.failure() {
            return Err(error);
        }
        if matches!(self.state, State::Header) {
            return Err(self.tags.fail(FlvError::BadHeader("the stream ended inside it")));
        }
        self.held = BytesMut::new();
        self.tags.finish(out)
    }

    /// The next `length` bytes, or nothing until they have all arrived (what
    /// has is kept). A piece that lies whole in `input` is a slice of it.
    fn take(&mut self, length: usize, input: &mut Bytes) -> Option<Bytes> {
        if self.held.is_empty() && input.len() >= length {
            return Some(input.split_to(length));
        }
        let wanted = length.saturating_sub(self.held.len()).min(input.len());
        self.held.extend_from_slice(&input.split_to(wanted));
        (self.held.len() >= length).then(|| self.held.split().freeze())
    }

    /// Passes over `left` bytes; `State::PreviousSize` once they are all gone,
    /// and nothing while some are still to come (the state keeps the count).
    fn pass(&mut self, left: usize, input: &mut Bytes, rest: fn(usize) -> State) -> Option<State> {
        let now = left.min(input.len());
        let _passed = input.split_to(now);
        if now == left {
            return Some(State::PreviousSize);
        }
        self.state = rest(left - now);
        None
    }
}
