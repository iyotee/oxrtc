//! Chunks to messages.

use std::collections::HashMap;

use bytes::{Buf, BytesMut};

use super::{ChunkError, ChunkLimits, DEFAULT_CHUNK_SIZE, EXTENDED, MAX_CHUNK_SIZE};
use crate::message::{ABORT, Message, SET_CHUNK_SIZE};

/// How much room a partial message is given at a time: its declared length is
/// not trusted with an allocation.
const GROW: usize = 64 * 1024;

/// What a reader has seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReaderStats {
    /// Chunks read by header format, 0 to 3.
    pub chunks: [u64; 4],
    /// Messages handed out.
    pub messages: u64,
    /// Messages read past: longer than [`ChunkLimits::max_message`].
    pub too_long: u64,
    /// Messages read past: no room left in
    /// [`ChunkLimits::max_partial_bytes`].
    pub over_budget: u64,
    /// Partial messages dropped by an Abort, or by a new header on their
    /// chunk stream.
    pub dropped: u64,
}

/// A message that is not whole yet.
#[derive(Debug)]
struct Partial {
    received: usize,
    /// `None` when the message is read past.
    data: Option<BytesMut>,
}

/// What a chunk stream's last header said.
#[derive(Debug, Default)]
struct Stream {
    timestamp: u32,
    /// What a format 3 header adds to the timestamp when it starts a message.
    delta: u32,
    length: usize,
    type_id: u8,
    stream_id: u32,
    /// The last header of format 0, 1 or 2 had the extended field, so every
    /// format 3 chunk after it carries one too.
    extended: bool,
    partial: Option<Partial>,
}

/// The chunk being read: its stream, and how much of its payload is to come.
#[derive(Clone, Copy, Debug)]
struct Current {
    id: u32,
    left: usize,
}

/// Reads the chunk stream of one connection.
///
/// Set Chunk Size and Abort take effect here, because the bytes after them
/// depend on it; both are handed out like any other message.
#[derive(Debug)]
pub struct ChunkReader {
    limits: ChunkLimits,
    chunk_size: usize,
    streams: HashMap<u32, Stream>,
    current: Option<Current>,
    buffered: usize,
    stats: ReaderStats,
}

/// The big-endian number of up to four bytes of `bytes`.
fn number(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0, |n, &b| (n << 8) | u32::from(b))
}

impl ChunkReader {
    /// A reader with the 128-byte chunks every connection starts with.
    #[must_use]
    pub fn new(limits: ChunkLimits) -> Self {
        Self {
            limits,
            chunk_size: DEFAULT_CHUNK_SIZE,
            streams: HashMap::new(),
            current: None,
            buffered: 0,
            stats: ReaderStats::default(),
        }
    }

    /// The next whole message in `input`, whose bytes are consumed as they are
    /// understood. `None` asks for more bytes: what is then left in `input` is
    /// the start of one header, fewer than [`super::MAX_HEADER`] bytes.
    ///
    /// # Errors
    ///
    /// The stream cannot be understood any further: close.
    pub fn read(&mut self, input: &mut BytesMut) -> Result<Option<Message>, ChunkError> {
        loop {
            let whole = match self.current {
                Some(current) => {
                    if input.is_empty() {
                        return Ok(None);
                    }
                    let take = current.left.min(input.len());
                    self.keep(current.id, input.chunk().get(..take).unwrap_or_default());
                    input.advance(take);
                    let left = current.left - take;
                    self.current = (left > 0).then_some(Current { id: current.id, left });
                    if left > 0 {
                        continue;
                    }
                    current.id
                }
                None => match self.header(input)? {
                    Some(id) => {
                        if self.current.is_some() {
                            continue;
                        }
                        // A message of no bytes is whole with its header.
                        id
                    }
                    None => return Ok(None),
                },
            };
            if let Some(message) = self.finish(whole)? {
                return Ok(Some(message));
            }
        }
    }

    /// The bytes of partial messages held now.
    #[must_use]
    pub fn buffered(&self) -> usize {
        self.buffered
    }

    /// The peer's chunk size.
    #[must_use]
    pub fn chunk_size(&self) -> usize {
        self.chunk_size
    }

    /// What has been seen.
    #[must_use]
    pub fn stats(&self) -> ReaderStats {
        self.stats
    }

    /// Reads one chunk header, when all of it is there, and sets up the
    /// payload that follows. Returns the chunk stream it is for.
    fn header(&mut self, input: &mut BytesMut) -> Result<Option<u32>, ChunkError> {
        let data = input.chunk();
        let Some(&first) = data.first() else { return Ok(None) };
        let format = first >> 6;
        let (basic, id) = match (first & 0x3f, data.get(1), data.get(2)) {
            (0, Some(&b), _) => (2, 64 + u32::from(b)),
            (1, Some(&b), Some(&c)) => (3, 64 + u32::from(b) + 256 * u32::from(c)),
            (0 | 1, ..) => return Ok(None),
            (low, ..) => (1, u32::from(low)),
        };
        let size = match format {
            0 => 11,
            1 => 7,
            2 => 3,
            _ => 0,
        };
        let Some(fields) = data.get(basic..basic + size) else { return Ok(None) };
        let known = self.streams.get(&id);
        if known.is_none() {
            // Formats 2 and 3 state no length: there must be one before them.
            // A format 1 first (librtmp-era peers) states all a message needs
            // but its message stream, which is then 0.
            if format >= 2 {
                return Err(ChunkError::NoHeader { id, format });
            }
            if self.streams.len() >= self.limits.max_chunk_streams {
                return Err(ChunkError::TooManyStreams(self.limits.max_chunk_streams));
            }
        }
        let field = fields.get(..3).map(number);
        let extended = match field {
            Some(field) => field == EXTENDED,
            None => known.is_some_and(|s| s.extended),
        };
        let total = basic + size + if extended { 4 } else { 0 };
        let Some(after) = data.get(basic + size..total) else { return Ok(None) };
        let time = if extended { Some(number(after)) } else { field };
        let length = fields.get(3..6).map(|b| number(b) as usize);
        let type_id = fields.get(6).copied();
        let stream_id = fields.get(7..11).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
        input.advance(total);

        if let Some(count) = self.stats.chunks.get_mut(usize::from(format)) {
            *count += 1;
        }
        let stream = self.streams.entry(id).or_default();
        // A new header on a stream whose message is not whole: that one is
        // given up.
        if format != 3
            && let Some(partial) = stream.partial.take()
        {
            self.buffered -= partial.data.map_or(0, |d| d.len());
            self.stats.dropped += 1;
        }
        if stream.partial.is_none() {
            if let Some(length) = length {
                stream.length = length;
            }
            if let Some(type_id) = type_id {
                stream.type_id = type_id;
            }
            if let Some(stream_id) = stream_id {
                stream.stream_id = stream_id;
            }
            match (format, time) {
                (0, Some(time)) => {
                    stream.timestamp = time;
                    // What a format 3 message after this one adds (1.0
                    // specification, 5.3.1.2.4).
                    stream.delta = time;
                    stream.extended = extended;
                }
                (1 | 2, Some(delta)) => {
                    stream.delta = delta;
                    stream.timestamp = stream.timestamp.wrapping_add(delta);
                    stream.extended = extended;
                }
                _ => stream.timestamp = stream.timestamp.wrapping_add(stream.delta),
            }
            let too_long = stream.length > self.limits.max_message;
            self.stats.too_long += u64::from(too_long);
            stream.partial = Some(Partial { received: 0, data: (!too_long).then(BytesMut::new) });
        }
        let left = stream.length - stream.partial.as_ref().map_or(0, |p| p.received);
        let left = left.min(self.chunk_size);
        self.current = (left > 0).then_some(Current { id, left });
        Ok(Some(id))
    }

    /// Adds `piece` to the partial message of a stream, within the budget.
    fn keep(&mut self, id: u32, piece: &[u8]) {
        let Some(stream) = self.streams.get_mut(&id) else { return };
        let length = stream.length;
        let Some(partial) = stream.partial.as_mut() else { return };
        partial.received += piece.len();
        let Some(data) = partial.data.as_mut() else { return };
        if self.buffered + piece.len() > self.limits.max_partial_bytes {
            self.buffered -= data.len();
            partial.data = None;
            self.stats.over_budget += 1;
            return;
        }
        if data.capacity() - data.len() < piece.len() {
            let wanted = data.len().max(GROW).min(length - data.len());
            data.reserve(wanted.max(piece.len()));
        }
        data.extend_from_slice(piece);
        self.buffered += piece.len();
    }

    /// The message of a stream whose last chunk has been read, if it is whole
    /// and was kept.
    fn finish(&mut self, id: u32) -> Result<Option<Message>, ChunkError> {
        let Some(stream) = self.streams.get_mut(&id) else { return Ok(None) };
        let length = stream.length;
        let Some(partial) = stream.partial.take_if(|p| p.received >= length) else { return Ok(None) };
        let Some(data) = partial.data else { return Ok(None) };
        self.buffered -= data.len();
        let message = Message {
            chunk_stream_id: id,
            timestamp: stream.timestamp,
            type_id: stream.type_id,
            stream_id: stream.stream_id,
            payload: data.freeze(),
        };
        self.control(&message)?;
        self.stats.messages += 1;
        Ok(Some(message))
    }

    /// The two control messages that change how the bytes after them read.
    fn control(&mut self, message: &Message) -> Result<(), ChunkError> {
        let Some(value) = message.payload.get(..4).map(number) else { return Ok(()) };
        match message.type_id {
            SET_CHUNK_SIZE => {
                if value == 0 || value > MAX_CHUNK_SIZE {
                    return Err(ChunkError::ChunkSize(value));
                }
                self.chunk_size = value as usize;
            }
            ABORT => {
                if let Some(partial) = self.streams.get_mut(&value).and_then(|s| s.partial.take()) {
                    self.buffered -= partial.data.map_or(0, |d| d.len());
                    self.stats.dropped += 1;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
