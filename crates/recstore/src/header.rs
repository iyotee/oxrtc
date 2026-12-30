//! What a segment's file says of itself, and who reads it. The store knows no
//! container: it is given a [`Probe`] (the fMP4 one is in `oxrtc-mp4`).

use std::path::Path;
use std::time::Duration;

/// Where a segment stands in a run of the recorder, from its `mtxi` box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// The run: the same for every segment of one connection to a source.
    pub stream_id: [u8; 16],
    /// The segment's number within the run.
    pub number: u64,
}

/// What a segment's file says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// How long the media of the file lasts.
    pub duration: Duration,
    /// A signature of the tracks and their codec configuration: two files with
    /// the same one hold the same tracks. Compared only within one process.
    pub tracks: u64,
    /// The run the file belongs to, absent from a file another program wrote.
    pub run: Option<Run>,
}

/// Reads a segment's file.
pub trait Probe: Send + Sync {
    /// What the file at `path` says, or `None` when it cannot be read or holds
    /// no media yet (an empty file, a header with no part). Reads no sample.
    fn probe(&self, path: &Path) -> Option<Header>;
}
