//! The gap filler: a slate for a stream whose source is away (F24, D-record
//! in `docs/DECISIONS.md`).
//!
//! The contract only: this module does no I/O and knows no codec beyond
//! [`TrackInfo`]. While a slot is away, a generator made by the application's
//! [`GapMaker`] ([`crate::Hub::set_gap_maker`]; the core knows no encoder, as it
//! knows no FFmpeg for [`crate::h264_transcode`]) publishes slate frames into
//! the slot's own channel, so consumers, aliases, derived streams, the GOP cache
//! and every egress see one source whose track list changes, which they already
//! handle. The slate is never the source's: it never counts as a frame the source
//! delivered (`last_frame`, cadence, picture rate, the watchdog, the counters).
//!
//! Everything here is bounded: see the `MAX_*` constants.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use thiserror::Error;

pub use crate::gap_force::{ForcedGap, GapForce, MAX_FORCE};
use crate::media::{Codec, TrackInfo};

/// What a slot carries: the track list a consumer is told (kinds, codecs, clock
/// rates, channels, parameter sets).
pub type Shape = Vec<TrackInfo>;

/// The longest text of a slate, in bytes.
pub const MAX_TEXT_BYTES: usize = 256;
/// The widest picture of a slate.
pub const MAX_WIDTH: u32 = 8192;
/// The tallest picture of a slate.
pub const MAX_HEIGHT: u32 = 4320;
/// The default picture of a slate whose camera's size is unknown.
pub const DEFAULT_SIZE: (u32, u32) = (1280, 720);
/// The most bytes a generator holds as cached frames.
pub const MAX_CACHED_BYTES: usize = 4 * 1024 * 1024;
/// The largest `file` a slate loops, in bytes.
pub const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
/// The largest `image` a slate shows, in bytes.
pub const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// The default number of generators at once.
pub const DEFAULT_MAX_ACTIVE: usize = 64;
/// The most generators at once an operator may allow.
pub const MAX_ACTIVE_CEILING: usize = 1024;
/// The most holds ([`GapConfig::hold`]) a hub keeps at once.
pub const MAX_HOLDS: usize = 512;
/// The source's frames are held, while a slate runs, up to this many bytes
/// before the cutover.
pub const CUTOVER_MAX_BYTES: usize = 4 * 1024 * 1024;
/// ... or up to this long, whichever comes first.
pub const CUTOVER_MAX_AGE: Duration = Duration::from_secs(2);
/// A source that sends no video keyframe for this long after it returned is
/// cut over at its first frame, with a discontinuity.
pub const CUTOVER_NO_KEYFRAME: Duration = Duration::from_secs(3);

/// Why a slot is away: what the slate says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GapCause {
    /// It never delivered since a consumer asked for it.
    Connecting,
    /// It delivered, then dropped, stalled or ended.
    Away,
    /// Its credentials were refused (an authentication failure).
    Refused,
    /// It is unsupported or declined: retrying cannot fix it.
    Failed,
    /// The operator's maintenance slate on a healthy stream.
    Forced,
}

impl GapCause {
    /// Every cause, in the order of the documentation.
    pub const ALL: [GapCause; 5] =
        [GapCause::Connecting, GapCause::Away, GapCause::Refused, GapCause::Failed, GapCause::Forced];

    /// The word the listing, the log and the text keys use.
    pub fn name(self) -> &'static str {
        match self {
            GapCause::Connecting => "connecting",
            GapCause::Away => "away",
            GapCause::Refused => "refused",
            GapCause::Failed => "failed",
            GapCause::Forced => "forced",
        }
    }

    /// The cause named `word`, if any.
    pub fn parse(word: &str) -> Option<GapCause> {
        GapCause::ALL.into_iter().find(|cause| cause.name() == word)
    }
}

/// Why a generator could not be opened.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GapError {
    /// No generator makes this codec ([`GapMaker::supports`]).
    #[error("no slate can be made in {0:?}")]
    Unsupported(Codec),
    /// The request itself is out of bounds (text, size, file, image).
    #[error("slate request refused: {0}")]
    Invalid(&'static str),
    /// The generator failed to start (its encoder, its file).
    #[error("slate generator failed: {0}")]
    Failed(String),
}

/// The operator's file for a slate: the bytes were read by the binary at load
/// (the core never reads a file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapFile {
    /// The file's name, for messages only.
    pub name: String,
    /// Its bytes, at most [`MAX_FILE_BYTES`].
    pub bytes: Bytes,
}

/// The text of a slate for each cause; `None` is the built-in text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GapText {
    /// For [`GapCause::Connecting`].
    pub connecting: Option<String>,
    /// For [`GapCause::Away`] (the `offline` key).
    pub away: Option<String>,
    /// For [`GapCause::Refused`].
    pub refused: Option<String>,
    /// For [`GapCause::Failed`].
    pub failed: Option<String>,
    /// For [`GapCause::Forced`].
    pub forced: Option<String>,
}

impl GapText {
    /// The configured text for `cause`, if any.
    pub fn of(&self, cause: GapCause) -> Option<&str> {
        match cause {
            GapCause::Connecting => self.connecting.as_deref(),
            GapCause::Away => self.away.as_deref(),
            GapCause::Refused => self.refused.as_deref(),
            GapCause::Failed => self.failed.as_deref(),
            GapCause::Forced => self.forced.as_deref(),
        }
    }
}

/// How one stream's slate behaves (the `always_available` section, parsed by
/// the application; the defaults are those of `docs/CONFIGURATION.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapConfig {
    /// A source that delivered and went away: how long before the slate.
    pub after: Duration,
    /// A source being connected for a consumer that has no picture yet: how
    /// long before the slate (zero: at once).
    pub connect: Duration,
    /// A live source silent this long is away; `None`: derived from its cadence.
    pub quiet: Option<Duration>,
    /// The shortest slate, so that a flapping source does not flash.
    pub min_slate: Duration,
    /// Keep the source connected with no consumer.
    pub hold: bool,
    /// Whether the recorder records the slate.
    pub recorded: bool,
    /// The slate's tracks, when the operator fixes them.
    pub tracks: Option<Shape>,
    /// The video codec of a slate whose source's codec cannot be made;
    /// `None` is `same`.
    pub codec: Option<Codec>,
    /// The picture's width when the camera's is unknown.
    pub width: u32,
    /// The picture's height when the camera's is unknown.
    pub height: u32,
    /// Pictures a second; `None`: 10 (Motion JPEG: 1).
    pub fps: Option<u32>,
    /// What the slate says, for each cause.
    pub text: GapText,
    /// A second line with the time the source has been away.
    pub clock: bool,
    /// The background colour, RGB.
    pub background: [u8; 3],
    /// The text colour, RGB.
    pub foreground: [u8; 3],
    /// The operator's own segment, looped.
    pub file: Option<GapFile>,
    /// A still as the slate, as the operator gave it (JPEG, PNG, ...).
    pub image: Option<Bytes>,
    /// The generators at once, process-wide.
    pub max_active: usize,
}

impl Default for GapConfig {
    fn default() -> Self {
        Self {
            after: Duration::from_millis(500),
            connect: Duration::from_millis(2000),
            quiet: None,
            min_slate: Duration::from_millis(1000),
            hold: false,
            recorded: false,
            tracks: None,
            codec: None,
            width: DEFAULT_SIZE.0,
            height: DEFAULT_SIZE.1,
            fps: None,
            text: GapText::default(),
            clock: true,
            background: [0x20, 0x20, 0x20],
            foreground: [0xe0, 0xe0, 0xe0],
            file: None,
            image: None,
            max_active: DEFAULT_MAX_ACTIVE,
        }
    }
}

impl GapConfig {
    /// Checks every bound of the contract: what a maker may rely on.
    pub fn check(&self) -> Result<(), GapError> {
        let texts = GapCause::ALL.into_iter().filter_map(|cause| self.text.of(cause));
        if texts.into_iter().any(|text| text.len() > MAX_TEXT_BYTES) {
            return Err(GapError::Invalid("text longer than 256 bytes"));
        }
        if !(16..=MAX_WIDTH).contains(&self.width) || !(16..=MAX_HEIGHT).contains(&self.height) {
            return Err(GapError::Invalid("picture size out of 16x16 to 8192x4320"));
        }
        if self.fps.is_some_and(|fps| !(1..=30).contains(&fps)) {
            return Err(GapError::Invalid("fps out of 1 to 30"));
        }
        if self.file.as_ref().is_some_and(|file| file.bytes.len() > MAX_FILE_BYTES) {
            return Err(GapError::Invalid("file larger than 64 MiB"));
        }
        if self.image.as_ref().is_some_and(|image| image.len() > MAX_IMAGE_BYTES) {
            return Err(GapError::Invalid("image larger than 16 MiB"));
        }
        if self.file.is_some() && self.tracks.is_some() {
            return Err(GapError::Invalid("file and tracks are exclusive"));
        }
        if !(1..=MAX_ACTIVE_CEILING).contains(&self.max_active) {
            return Err(GapError::Invalid("max_active out of 1 to 1024"));
        }
        Ok(())
    }
}

/// What a generator is asked to make.
#[derive(Debug, Clone)]
pub struct GapRequest {
    /// The stream's name, for the text.
    pub stream: String,
    /// Why the slot is away.
    pub cause: GapCause,
    /// What the slate must carry.
    pub shape: Shape,
    /// The wall time the source went away (the first demand for
    /// [`GapCause::Connecting`]).
    pub since: SystemTime,
    /// The stream's slate configuration.
    pub config: Arc<GapConfig>,
}

/// One frame of a slate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapFrame {
    /// The index of the track in [`GapRun::tracks`].
    pub track: u8,
    /// The presentation time in the track's own clock, from 0 at the open.
    pub pts: i64,
    /// Whether a decoder can start here.
    pub keyframe: bool,
    /// The frame, in the form the track's codec has everywhere in the core
    /// (length-prefixed NAL units for H.264 and H.265).
    pub data: Bytes,
}

/// A generator of slate frames for one slot, one run of the slate.
pub trait GapRun: Send + 'static {
    /// The list consumers are told, parameter sets included.
    fn tracks(&self) -> Vec<TrackInfo>;
    /// Appends the frames due by `elapsed` since the open, in order, with their
    /// presentation times in each track's own clock. The first frame of the
    /// first call is a keyframe of every video track.
    fn poll(&mut self, elapsed: Duration, out: &mut Vec<GapFrame>);
    /// When to call [`GapRun::poll`] again, since the open: bounds the timer.
    fn next_due(&self) -> Duration;
    /// The text may change with the cause or the time: later frames show it.
    fn update(&mut self, cause: GapCause, now: SystemTime);
}

/// What makes a hub's slates, once the application set it
/// ([`crate::Hub::set_gap_maker`]); never set, there is none and a slot behaves
/// as it always did.
pub trait GapMaker: Send + Sync + 'static {
    /// Whether a slate of this codec can be made.
    fn supports(&self, codec: Codec) -> bool;
    /// Opens a generator, or says why not (the slot then keeps its old
    /// behaviour for this outage and says so once).
    fn open(&self, request: &GapRequest) -> Result<Box<dyn GapRun>, GapError>;
}

/// What gives a stream its slate configuration when none was set for its name
/// ([`crate::Hub::set_gap_resolver`]): the application's selectors (`*`, a
/// pattern), asked when a slot looks, so a stream made after the start is
/// covered too.
pub type GapResolver = Arc<dyn Fn(&str) -> Option<Arc<GapConfig>> + Send + Sync>;

/// The maker that makes nothing: what a binary without generators hands the
/// hub, and what the tests of the contract use.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoGapMaker;

impl GapMaker for NoGapMaker {
    fn supports(&self, _codec: Codec) -> bool {
        false
    }

    fn open(&self, request: &GapRequest) -> Result<Box<dyn GapRun>, GapError> {
        let codec = request.shape.iter().map(|track| track.codec).next().unwrap_or(Codec::H264);
        Err(GapError::Unsupported(codec))
    }
}

#[cfg(test)]
#[path = "gap_tests.rs"]
mod tests;
