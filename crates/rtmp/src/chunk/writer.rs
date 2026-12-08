//! Messages to chunks.
//!
//! A message is written whole, its chunks back to back: go2rtc 1.9.15 reads a
//! message at a time and does not survive two interleaved. A caller keeps its
//! chunk stream ids below 64: neither go2rtc nor MediaMTX 1.21.3 reads the
//! longer basic headers.
//!
//! The first message of a chunk stream has a format 0 header; the next ones of
//! the same message stream state only what changed (format 1: length, type and
//! the time since the last one; format 2: the time). A format 3 header is
//! written for the further chunks of a message only, never to start one:
//! go2rtc 1.9.15 does not advance its clock on it.

use std::collections::HashMap;

use super::{CHUNK_STREAM_IDS, ChunkError, DEFAULT_CHUNK_SIZE, EXTENDED, MAX_CHUNK_SIZE, MAX_MESSAGE};
use crate::message::{Control, Message};

/// What was last written on a chunk stream.
#[derive(Clone, Copy, Debug)]
struct Last {
    timestamp: u32,
    length: usize,
    type_id: u8,
    stream_id: u32,
}

/// Writes the chunk stream of one connection.
#[derive(Debug)]
pub struct ChunkWriter {
    chunk_size: usize,
    last: HashMap<u32, Last>,
}

impl Default for ChunkWriter {
    fn default() -> Self {
        Self { chunk_size: DEFAULT_CHUNK_SIZE, last: HashMap::new() }
    }
}

/// The basic header of a chunk: 1, 2 or 3 bytes.
fn basic(out: &mut Vec<u8>, format: u8, id: u32) {
    let high = format << 6;
    let [low, second, ..] = id.saturating_sub(64).to_le_bytes();
    match id {
        0..=63 => out.push(high | id.to_le_bytes()[0]),
        64..=319 => out.extend_from_slice(&[high, low]),
        _ => out.extend_from_slice(&[high | 1, low, second]),
    }
}

/// The low three bytes of `value`, big endian.
fn u24(out: &mut Vec<u8>, value: u32) {
    let [_, a, b, c] = value.to_be_bytes();
    out.extend_from_slice(&[a, b, c]);
}

impl ChunkWriter {
    /// The size of the chunks written now.
    #[must_use]
    pub fn chunk_size(&self) -> usize {
        self.chunk_size
    }

    /// Appends a Set Chunk Size of `size` to `out` and writes with it from
    /// then on.
    ///
    /// # Errors
    ///
    /// A size of 0 or above 16 MiB.
    pub fn set_chunk_size(&mut self, size: u32, out: &mut Vec<u8>) -> Result<(), ChunkError> {
        if size == 0 || size > MAX_CHUNK_SIZE {
            return Err(ChunkError::ChunkSize(size));
        }
        self.write(&Control::SetChunkSize(size).message(), out)?;
        self.chunk_size = size as usize;
        Ok(())
    }

    /// Appends `message` to `out` as chunks.
    ///
    /// # Errors
    ///
    /// A chunk stream id outside 2 to 65599, or a payload over 16 MiB less a
    /// byte. Nothing is written then.
    pub fn write(&mut self, message: &Message, out: &mut Vec<u8>) -> Result<(), ChunkError> {
        let id = message.chunk_stream_id;
        let length = message.payload.len();
        if !CHUNK_STREAM_IDS.contains(&id) {
            return Err(ChunkError::StreamId(id));
        }
        if length > MAX_MESSAGE {
            return Err(ChunkError::TooLong(length));
        }
        // A time before the last one cannot be said as a difference: format 0.
        let before = self.last.get(&id).copied().filter(|last| {
            last.stream_id == message.stream_id && message.timestamp.wrapping_sub(last.timestamp) < 1 << 31
        });
        let (format, time) = match before {
            None => (0, message.timestamp),
            Some(last) => {
                let delta = message.timestamp.wrapping_sub(last.timestamp);
                let same = last.length == length && last.type_id == message.type_id;
                (if same { 2 } else { 1 }, delta)
            }
        };
        let extended = time >= EXTENDED;
        let chunks = length.div_ceil(self.chunk_size).max(1);
        out.reserve(length + super::MAX_HEADER + (chunks - 1) * 7);

        basic(out, format, id);
        u24(out, time.min(EXTENDED));
        if format <= 1 {
            // At most MAX_MESSAGE, checked above.
            u24(out, u32::try_from(length).unwrap_or(EXTENDED));
            out.push(message.type_id);
        }
        if format == 0 {
            out.extend_from_slice(&message.stream_id.to_le_bytes());
        }
        if extended {
            out.extend_from_slice(&time.to_be_bytes());
        }
        for (index, piece) in message.payload.chunks(self.chunk_size).enumerate() {
            if index > 0 {
                basic(out, 3, id);
                if extended {
                    out.extend_from_slice(&time.to_be_bytes());
                }
            }
            out.extend_from_slice(piece);
        }
        self.last.insert(
            id,
            Last { timestamp: message.timestamp, length, type_id: message.type_id, stream_id: message.stream_id },
        );
        Ok(())
    }
}
