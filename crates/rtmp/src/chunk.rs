//! The chunk stream: messages cut into chunks and put together again.
//!
//! A chunk is a basic header (a format of 2 bits and a chunk stream id, 1 to 3
//! bytes), a message header of 11, 7, 3 or 0 bytes by that format, an extended
//! timestamp of 4 bytes when the 24-bit field is all ones, and up to the chunk
//! size of the message's payload. Format 0 states everything; 1 keeps the
//! message stream; 2 the length and type too; 3 states nothing: it goes on with
//! the message in progress, or starts one like the last.
//!
//! Everything a peer can make the reader hold is bounded ([`ChunkLimits`]).

mod reader;
#[cfg(test)]
mod tests;
mod writer;

pub use reader::{ChunkReader, ReaderStats};
pub use writer::ChunkWriter;

/// The chunk size both ends start with.
pub const DEFAULT_CHUNK_SIZE: usize = 128;

/// The chunk size this end announces for what it writes.
pub const OUR_CHUNK_SIZE: u32 = 4096;

/// The largest chunk size taken from a peer: a message is shorter than this.
pub const MAX_CHUNK_SIZE: u32 = 1 << 24;

/// The longest message the format can state.
pub const MAX_MESSAGE: usize = 0xff_ffff;

/// The first and last chunk stream ids; 0 and 1 are the basic header's marks
/// for its longer forms.
pub const CHUNK_STREAM_IDS: std::ops::RangeInclusive<u32> = 2..=65_599;

/// The 24-bit field's value that says a 32-bit one follows.
const EXTENDED: u32 = 0xff_ffff;

/// The longest header a chunk can have: 3, 11 and 4 bytes. A reader leaves
/// less than this unread.
pub const MAX_HEADER: usize = 18;

/// What a reader holds for one connection, at most.
#[derive(Clone, Copy, Debug)]
pub struct ChunkLimits {
    /// A longer message is read past, chunk by chunk, without being kept.
    pub max_message: usize,
    /// The bytes of all partial messages together; the message that would
    /// pass it is read past.
    pub max_partial_bytes: usize,
    /// How many chunk stream ids a peer may use; one more ends the
    /// connection.
    pub max_chunk_streams: usize,
}

impl Default for ChunkLimits {
    fn default() -> Self {
        // A message is a frame and a few bytes of tag header: 8 MiB of frame
        // is the core's default bound.
        let max_message = 8 * 1024 * 1024 + 1024;
        Self { max_message, max_partial_bytes: 2 * max_message, max_chunk_streams: 64 }
    }
}

/// Why a chunk stream cannot go on (or a message cannot be written).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ChunkError {
    /// A chunk refers to a header its stream never had.
    #[error("chunk stream {id} starts with a format {format} header")]
    NoHeader {
        /// The chunk stream.
        id: u32,
        /// The format.
        format: u8,
    },
    /// More chunk stream ids than the limit.
    #[error("more than {0} chunk streams")]
    TooManyStreams(usize),
    /// A Set Chunk Size of 0 or above 16 MiB.
    #[error("chunk size {0} is out of range")]
    ChunkSize(u32),
    /// A message to write on an id the format has no room for.
    #[error("chunk stream id {0} is out of range")]
    StreamId(u32),
    /// A message to write that is longer than 24 bits can state.
    #[error("a message of {0} bytes cannot be written")]
    TooLong(usize),
}
