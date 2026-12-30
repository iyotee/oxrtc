//! [`TagDemuxer`]: the one place that knows what an FLV tag says. An RTMP
//! message of type 8, 9 or 18 is an FLV tag body, so the RTMP server, the RTMP
//! client and the HTTP routes all end here, whether the tags come inside an FLV
//! file ([`crate::Demuxer`]) or one by one.
//!
//! Sans I/O: the caller hands in the tag, the clock, and a list to put events
//! in. The tracks are announced once, when the stream has shown what it has
//! (or has waited long enough), and the frames that came while it waited are
//! held and then given after them.

use std::time::Instant;

use bytes::Bytes;
use oxrtc_core::{Codec, Frame, MediaKind, TrackInfo};

use crate::error::{FlvError, Refusal};
use crate::events::{Counters, Event, Limits};
use crate::header::TagKind;
use crate::metadata;
use crate::timeline::Timeline;

/// A track the stream has shown: where it is in the list and what it is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Slot {
    pub(crate) index: u8,
    pub(crate) codec: Codec,
    pub(crate) rate: u32,
    pub(crate) channels: u16,
    /// Video: bytes of a NAL's prefix in the frames.
    pub(crate) nal_length_size: u8,
    /// Video: a keyframe has been given out.
    pub(crate) started: bool,
}

/// Reads FLV tags into tracks and frames.
#[derive(Debug)]
pub struct TagDemuxer {
    pub(crate) limits: Limits,
    pub(crate) timeline: Timeline,
    pub(crate) counters: Counters,
    pub(crate) tracks: Vec<TrackInfo>,
    pub(crate) video: Option<Slot>,
    pub(crate) audio: Option<Slot>,
    pub(crate) announced: bool,
    probe_start: Option<Instant>,
    /// What the file header's flags say is there (a clear flag says nothing).
    flagged: [bool; 2],
    /// What the metadata names: video, audio.
    named: Option<[bool; 2]>,
    pub(crate) refused: [Option<Refusal>; 2],
    pending: Vec<Frame>,
    pending_bytes: usize,
    unknown_run: u32,
    failed: Option<FlvError>,
}

pub(crate) fn at(kind: MediaKind) -> usize {
    match kind {
        MediaKind::Video => 0,
        _ => 1,
    }
}

impl TagDemuxer {
    /// A reader with these bounds.
    pub fn new(limits: Limits) -> Self {
        Self {
            timeline: Timeline::new(limits.reorder_ms),
            limits,
            counters: Counters::default(),
            tracks: Vec::new(),
            video: None,
            audio: None,
            announced: false,
            probe_start: None,
            flagged: [false; 2],
            named: None,
            refused: [None; 2],
            pending: Vec::new(),
            pending_bytes: 0,
            unknown_run: 0,
            failed: None,
        }
    }

    /// What the counters say so far.
    pub fn counters(&self) -> &Counters {
        &self.counters
    }

    /// The tracks found so far, in the order of their indexes.
    pub fn tracks(&self) -> &[TrackInfo] {
        &self.tracks
    }

    /// The bounds in force.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Notes what an FLV file header's flags say is there. A set flag makes
    /// the probe wait for that track; a clear one says nothing.
    pub fn flag(&mut self, video: bool, audio: bool) {
        self.flagged = [video, audio];
    }

    /// When the probe gives up waiting for a track, if it is still waiting:
    /// the instant to call [`TagDemuxer::tick`] at.
    pub fn deadline(&self) -> Option<Instant> {
        let waiting = !self.announced && (!self.tracks.is_empty() || self.refused.iter().any(Option::is_some));
        self.probe_start.filter(|_| waiting).map(|start| start + self.limits.probe_timeout)
    }

    /// Lets the probe notice that it has waited long enough.
    pub fn tick(&mut self, now: Instant, out: &mut Vec<Event>) -> Result<(), FlvError> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        let result = self.settle(now, out);
        self.note(result)
    }

    /// Takes one tag: its type byte, its timestamp in milliseconds and its
    /// body, which frames will be slices of.
    pub fn push_tag(
        &mut self,
        now: Instant,
        tag_type: u8,
        timestamp: u32,
        payload: Bytes,
        out: &mut Vec<Event>,
    ) -> Result<(), FlvError> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        self.counters.tags += 1;
        self.probe_start.get_or_insert(now);
        let result = self.tag(now, tag_type, timestamp, payload, out);
        self.note(result)
    }

    /// The stream ended: the tracks found are announced if they were still
    /// waiting, and [`Event::End`] follows. A stream that offered nothing but
    /// refused codecs is an error that names the first.
    pub fn finish(&mut self, out: &mut Vec<Event>) -> Result<(), FlvError> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        if !self.announced {
            if self.tracks.is_empty() {
                if let Some(refusal) = self.refused.iter().flatten().next() {
                    let error = FlvError::Unsupported(*refusal);
                    self.failed = Some(error.clone());
                    return Err(error);
                }
            } else {
                self.announce(out);
            }
        }
        out.push(Event::End);
        Ok(())
    }

    fn note(&mut self, result: Result<(), FlvError>) -> Result<(), FlvError> {
        if let Err(error) = &result {
            self.failed = Some(error.clone());
        }
        result
    }

    /// Notes a tag that was too large to be read at all ([`crate::Demuxer`]
    /// passes over it without holding it).
    pub(crate) fn skipped_oversize(&mut self) {
        self.counters.tags += 1;
        self.counters.oversize_tags += 1;
        self.unknown_run = 0;
    }

    /// Notes a `PreviousTagSize` that does not match the tag before it.
    pub(crate) fn previous_size_mismatch(&mut self) {
        self.counters.previous_size_mismatches += 1;
    }

    /// Makes `error` the answer to every later call.
    pub(crate) fn fail(&mut self, error: FlvError) -> FlvError {
        self.failed = Some(error.clone());
        error
    }

    pub(crate) fn failure(&self) -> Option<FlvError> {
        self.failed.clone()
    }

    fn tag(
        &mut self,
        now: Instant,
        tag_type: u8,
        timestamp: u32,
        payload: Bytes,
        out: &mut Vec<Event>,
    ) -> Result<(), FlvError> {
        if tag_type & 0x20 != 0 {
            self.counters.filtered_tags += 1;
            return Ok(());
        }
        let Some(kind) = TagKind::of(tag_type & 0x1F) else {
            self.counters.unknown_tags += 1;
            self.unknown_run += 1;
            return if self.unknown_run > self.limits.max_unknown_tags {
                Err(FlvError::LostSync(self.unknown_run))
            } else {
                Ok(())
            };
        };
        self.unknown_run = 0;
        if payload.len() > self.limits.max_tag_bytes {
            self.counters.oversize_tags += 1;
            return Ok(());
        }
        match kind {
            TagKind::Script => self.script(&payload, out),
            TagKind::Video => self.video_tag(timestamp, &payload, out)?,
            TagKind::Audio => self.audio_tag(timestamp, &payload, out)?,
        }
        self.settle(now, out)
    }

    /// Metadata is given at once: it holds no picture and nothing waits for it.
    fn script(&mut self, payload: &[u8], out: &mut Vec<Event>) {
        match metadata::parse(payload, &self.limits.amf) {
            Ok(Some(meta)) => {
                self.named = Some([meta.names_video, meta.names_audio]);
                out.push(Event::Metadata(meta));
            }
            Ok(None) => {}
            Err(_) => self.counters.bad_scripts += 1,
        }
    }

    /// Gives a frame, or holds it while the tracks are not announced.
    pub(crate) fn emit(&mut self, frame: Frame, out: &mut Vec<Event>) {
        if self.announced {
            self.counters.frames += 1;
            out.push(Event::Frame(frame));
        } else {
            self.pending_bytes = self.pending_bytes.saturating_add(frame.data.len());
            self.pending.push(frame);
        }
    }

    /// Announces the tracks once nothing more is worth waiting for: each kind
    /// is there, refused or ruled out by the metadata (and the header's flags
    /// do not say otherwise), or the wait is over, or the frames held are
    /// over their bound.
    fn settle(&mut self, now: Instant, out: &mut Vec<Event>) -> Result<(), FlvError> {
        if self.announced {
            return Ok(());
        }
        let complete = [MediaKind::Video, MediaKind::Audio].into_iter().all(|kind| {
            let i = at(kind);
            let shown = match kind {
                MediaKind::Video => self.video.is_some(),
                _ => self.audio.is_some(),
            };
            let flagged = self.flagged.get(i).copied().unwrap_or(false);
            let ruled_out = !flagged && self.named.is_some_and(|named| !named.get(i).copied().unwrap_or(true));
            shown || self.refused.get(i).is_some_and(Option::is_some) || ruled_out
        });
        let waited =
            self.probe_start.is_some_and(|start| now.saturating_duration_since(start) >= self.limits.probe_timeout);
        let full =
            self.pending_bytes > self.limits.max_probe_bytes || self.pending.len() > self.limits.max_probe_frames;
        if !(complete || waited || full) {
            return Ok(());
        }
        if !self.tracks.is_empty() {
            self.announce(out);
        } else if let Some(refusal) = self.refused.iter().flatten().next() {
            return Err(FlvError::Unsupported(*refusal));
        }
        Ok(())
    }

    fn announce(&mut self, out: &mut Vec<Event>) {
        self.announced = true;
        out.push(Event::Tracks(self.tracks.clone()));
        self.pending_bytes = 0;
        for frame in std::mem::take(&mut self.pending) {
            self.counters.frames += 1;
            out.push(Event::Frame(frame));
        }
    }
}
