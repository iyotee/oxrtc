//! The contract of a raw-format reader, which every format of this crate and
//! of the other lanes (FLV, MPEG-TS, the FFmpeg and exec pipes) implements.

use oxrtc_core::{Frame, TrackInfo};

/// What a reader hands the pump after some bytes.
#[derive(Debug)]
pub enum Unit {
    /// The tracks of the stream, announced when they are known (again when
    /// they change: a PMT that does, a sequence header that does). The pump
    /// publishes the list to the core's sink.
    Tracks(Vec<TrackInfo>),
    /// A frame of a track of the latest list. Its `pts` is in the track's
    /// clock rate and on the stream's own clock; `received` is when it was
    /// made here, which the pump sets from the stream's clock when the
    /// reader's [`Dating`] says so.
    Frame(Frame),
    /// What came before and what comes after are not continuous (a lost
    /// stretch, a clock that restarted): the pump starts its clock again.
    Discontinuity,
    /// Something the reader wants counted.
    Note(Note),
}

/// What a reader reports about the bytes it read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// The reader lost sync and found it again, skipping this many bytes.
    Resync {
        /// Bytes thrown away.
        skipped: usize,
    },
    /// A unit it could not use and dropped.
    Dropped {
        /// Why, as a fixed phrase (never bytes of the stream).
        what: &'static str,
        /// Its size.
        bytes: usize,
    },
}

/// Why a reader refused the stream. The text is shown to whoever added the
/// source: it never carries bytes of the stream.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RawError {
    /// The stream is not what its header said, or broke the format's rules.
    #[error("{0}")]
    Protocol(String),
    /// A stream of the format that this build cannot carry (a codec the
    /// core has no name for, a sample format): asking again changes nothing.
    #[error("{0}")]
    Unsupported(String),
}

/// How a reader's frames are placed in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dating {
    /// Each frame's `received` is left as the reader made it, when the frame
    /// was built: for a stream whose own clock says nothing the arrival does
    /// not (a bare bitstream on a live connection). A paced pump dates the
    /// frame again as it publishes it, since it may have held it back.
    #[default]
    Arrival,
    /// `received` follows the stream's own clock: the first frame at its
    /// arrival, each later one as far on as its `pts` is from the first, never
    /// later than now. A camera's sound and picture keep the offset they were
    /// made with, whatever bursts the network delivered them in.
    Stream,
}

/// A parser of one format, fed the stream's bytes as they come, in pieces of
/// any size (one byte to 64 KiB), and giving the same units whatever the cut.
pub trait RawReader: Send {
    /// Takes the next bytes and appends the units they complete to `out`.
    /// Bytes that do not make a unit yet stay held (see [`held`](Self::held)).
    /// An error ends the stream: units appended before it are still taken.
    fn push(&mut self, data: &[u8], out: &mut Vec<Unit>) -> Result<(), RawError>;

    /// The stream ended: what is held and can still be a unit is appended.
    fn finish(&mut self, _out: &mut Vec<Unit>) {}

    /// Bytes the reader holds between calls (a bound the tests hold it to).
    fn held(&self) -> usize {
        0
    }

    /// How the frames are placed in time. Asked again at every frame: a reader
    /// that learns the stream's pace from the stream may change its answer.
    fn dating(&self) -> Dating {
        Dating::Arrival
    }

    /// Whether the stream's own pace is known well enough to hold the frames
    /// to it, so that a finite file served over TCP or HTTP plays at its own
    /// speed (the pump paces with [`DEFAULT_LEAD`](crate::DEFAULT_LEAD) when its spec asks
    /// for no pacing itself). Asked at every frame.
    fn paced(&self) -> bool {
        false
    }
}

/// What a reader is built with, from the source's fragment (`#fps=`,
/// `#program=`) and the core's limits.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ReaderOptions {
    /// `#fps=N` or `N/D`: the picture rate of a stream that does not say it.
    pub fps: Option<(u32, u32)>,
    /// `#program=N`: the program of a transport stream to read.
    pub program: Option<u32>,
    /// The largest frame the sink takes (`ProducerSink::max_frame_bytes`): a
    /// reader cuts or refuses what is longer, before it is whole.
    pub max_frame_bytes: usize,
}
