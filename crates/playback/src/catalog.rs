//! What answers a playback request: the recordings there are, as spans of
//! time, and the media of one of them.

use std::pin::Pin;
use std::time::Duration;

use bytes::Bytes;
use futures_util::Stream;
use oxrtc_core::BoxFuture;

use crate::query::{Cut, NO_SEGMENTS, Range};
use crate::time::WallTime;

/// Recorded media with no gap in it: one entry of a `list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Its first instant.
    pub start: WallTime,
    /// How long it lasts.
    pub duration: Duration,
}

/// One file of a stream's recordings, as the control API of MediaMTX lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileSegment {
    /// Its first instant.
    pub start: WallTime,
    /// How long it lasts, or `None` when the file does not say (an MPEG-TS
    /// file, or one whose header cannot be read).
    pub duration: Option<Duration>,
}

/// What a catalog keeps of one stream, without its files: read for every
/// stream of a page, so it is what an index holds already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamSummary {
    /// The stream's name.
    pub name: String,
    /// Whether this server is writing a file of it now.
    pub recording: bool,
    /// What its files weigh.
    pub bytes: u64,
    /// How many files there are.
    pub segments: usize,
    /// The first instant recorded.
    pub first: Option<WallTime>,
    /// The end of the last file: the last instant recorded.
    pub last: Option<WallTime>,
}

/// The chunks of a `get`'s body. Produced as they are pulled: a catalog
/// holds no more ahead of its reader than the chunk it is writing.
pub type Chunks = Pin<Box<dyn Stream<Item = std::io::Result<Bytes>> + Send>>;

/// The answer of a `get`.
pub struct Media {
    /// Its `Content-Type`.
    pub content_type: &'static str,
    /// Its body.
    pub body: Chunks,
}

impl std::fmt::Debug for Media {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Media").field("content_type", &self.content_type).finish_non_exhaustive()
    }
}

/// Why a catalog has no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    /// Nothing is recorded in what was asked (`404`).
    NoSegments,
    /// What is recorded cannot be given as asked (`400`).
    Refused(String),
    /// Reading the recordings failed (`500`). The reason names no file of the
    /// server's.
    Failed(String),
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSegments => f.write_str(NO_SEGMENTS),
            Self::Refused(why) | Self::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for CatalogError {}

/// The recordings, as the routes ask for them. Every `stream` given is one
/// [`crate::query::recordable`] takes.
pub trait Catalog: Send + Sync + 'static {
    /// Whether anything of `stream` is kept: the recordings of a stream that
    /// is no longer configured are still played back.
    fn knows<'a>(&'a self, stream: &'a str) -> BoxFuture<'a, bool>;

    /// The spans of `stream` within `range`, oldest first, never empty
    /// ([`CatalogError::NoSegments`] instead).
    fn list<'a>(&'a self, stream: &'a str, range: Range) -> BoxFuture<'a, Result<Vec<Span>, CatalogError>>;

    /// The streams that have recordings, by name, each with what is known
    /// of it at no cost: the order of `GET /api/recordings`.
    fn streams(&self) -> BoxFuture<'_, Result<Vec<StreamSummary>, CatalogError>>;

    /// The files of `stream`, oldest first: [`CatalogError::NoSegments`] is
    /// not an error here, a stream with nothing kept answers an empty list.
    fn segments<'a>(&'a self, stream: &'a str) -> BoxFuture<'a, Result<Vec<FileSegment>, CatalogError>>;

    /// The media of `cut`, whose duration is more than zero.
    fn get<'a>(&'a self, stream: &'a str, cut: &'a Cut) -> BoxFuture<'a, Result<Media, CatalogError>>;
}

/// The catalog of a server that keeps no recordings.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoRecordings;

impl Catalog for NoRecordings {
    fn knows<'a>(&'a self, _stream: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async { false })
    }

    fn list<'a>(&'a self, _stream: &'a str, _range: Range) -> BoxFuture<'a, Result<Vec<Span>, CatalogError>> {
        Box::pin(async { Err(CatalogError::NoSegments) })
    }

    fn streams(&self) -> BoxFuture<'_, Result<Vec<StreamSummary>, CatalogError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn segments<'a>(&'a self, _stream: &'a str) -> BoxFuture<'a, Result<Vec<FileSegment>, CatalogError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn get<'a>(&'a self, _stream: &'a str, _cut: &'a Cut) -> BoxFuture<'a, Result<Media, CatalogError>> {
        Box::pin(async { Err(CatalogError::NoSegments) })
    }
}
