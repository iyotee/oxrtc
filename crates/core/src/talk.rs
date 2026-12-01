//! Two-way audio: sound sent TO a camera's speaker (an ONVIF backchannel, a
//! vendor's own protocol), the contract every speaker and every sound source
//! of this server shares (F12).
//!
//! The core knows no protocol and decodes no sound. What it holds is the
//! shape of the exchange:
//!
//! - a [`Talker`] is a speaker a source driver can reach
//!   ([`crate::SourceDriver::talker`]): it says what it takes
//!   ([`Talker::formats`]) and opens a [`TalkLine`] in one of those formats
//!   ([`Talker::open`]). It is a session of its own, never the session that
//!   reads the camera: opening it costs the viewers of that camera nothing
//!   (go2rtc reconnects the reading session when a consumer needs the
//!   speaker, and every viewer sees a gap);
//! - a [`TalkLine`] is the sending end of an open line, bounded in bytes and
//!   in age, that never makes its sender wait ([`crate::talk_line`]);
//! - [`Stream::open_talk`](crate::Stream::open_talk) picks the first source
//!   of a stream, in the stream's order, whose speaker takes a format the
//!   input can be turned into, opens it and returns a [`TalkHandle`]
//!   ([`crate::talk_open`]) that accepts frames of the INPUT's format. The
//!   hub's [`TalkAdapter`] (installed by the binary, which has the codecs)
//!   turns an input into the speaker's format when they differ; with none
//!   only an input already in the speaker's format is accepted, as go2rtc
//!   does.
//!
//! Talk is an actuator: a speaker in a room. Everything here is bounded
//! ([`Limits::talk`]) and every line is a consumer of kind `talk/<origin>` in
//! the stream's listing.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use thiserror::Error;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::driver::BoxFuture;
use crate::media::{Codec, CodecParams, MediaKind};
use crate::queue::QueueBudget;
use crate::talk_line::{TalkLine, TalkReceiver};

/// Longest name [`TalkFormat::parse`] reads.
pub const MAX_FORMAT_NAME: usize = 48;

/// What a speaker takes: one entry per format a camera's backchannel offers,
/// in the camera's order of preference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TalkFormat {
    /// The codec.
    pub codec: Codec,
    /// RTP clock rate in Hz: the unit of [`TalkFrame::pts`].
    pub clock_rate: u32,
    /// Audio channels.
    pub channels: u16,
    /// Codec configuration the speaker announced (an AAC `AudioSpecificConfig`).
    pub params: CodecParams,
    /// The packet duration the speaker asks for (`a=ptime`), in ms.
    pub ptime_ms: Option<u16>,
    /// The longest packet duration it takes (`a=maxptime`), in ms.
    pub max_ptime_ms: Option<u16>,
}

impl TalkFormat {
    /// A format with no configuration and no packet duration.
    pub fn new(codec: Codec, clock_rate: u32, channels: u16) -> Self {
        Self { codec, clock_rate, channels, params: CodecParams::None, ptime_ms: None, max_ptime_ms: None }
    }

    /// The same, with the packet duration the speaker asks for.
    #[must_use]
    pub fn with_ptime(mut self, ptime_ms: u16) -> Self {
        self.ptime_ms = Some(ptime_ms);
        self
    }

    /// The same, with the longest packet duration the speaker takes.
    #[must_use]
    pub fn with_max_ptime(mut self, max_ptime_ms: u16) -> Self {
        self.max_ptime_ms = Some(max_ptime_ms);
        self
    }

    /// The same, with its codec configuration.
    #[must_use]
    pub fn with_params(mut self, params: CodecParams) -> Self {
        self.params = params;
        self
    }

    /// Whether `other` is the same sound: codec, clock rate and channels
    /// (what a frame can be passed through as).
    pub fn same_sound(&self, other: &Self) -> bool {
        self.codec == other.codec && self.clock_rate == other.clock_rate && self.channels == other.channels
    }

    /// Its name, as a listing shows it and [`Self::parse`] reads it:
    /// `pcma/8000`, `opus/48000/2` (the channels only when not one).
    pub fn name(&self) -> String {
        if self.channels == 1 {
            format!("{}/{}", self.codec.as_str(), self.clock_rate)
        } else {
            format!("{}/{}/{}", self.codec.as_str(), self.clock_rate, self.channels)
        }
    }

    /// Reads `codec/rate` or `codec/rate/channels` (`pcma/8000`,
    /// `opus/48000/2`): an audio codec of the core, a rate of 1 to 192000, 1
    /// to 8 channels. `None` for anything else, never a panic.
    pub fn parse(name: &str) -> Option<Self> {
        if name.len() > MAX_FORMAT_NAME {
            return None;
        }
        let mut parts = name.split('/');
        let codec = Codec::parse(parts.next()?)?;
        if codec.kind() != MediaKind::Audio {
            return None;
        }
        let clock_rate: u32 = parts.next()?.parse().ok().filter(|rate| (1..=192_000).contains(rate))?;
        let channels: u16 = match parts.next() {
            Some(text) => text.parse().ok().filter(|channels| (1..=8).contains(channels))?,
            None => 1,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Self::new(codec, clock_rate, channels))
    }
}

impl std::fmt::Display for TalkFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name())
    }
}

/// One audio packet going to a speaker (or coming from a sound source): `pts`
/// in the format's clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TalkFrame {
    /// Presentation time in the format's clock rate.
    pub pts: i64,
    /// The packet's payload (the codec's own, no RTP header).
    pub payload: Bytes,
    /// The RTP marker bit (some cameras want it on every packet).
    pub marker: bool,
}

impl TalkFrame {
    /// A frame with no marker.
    pub fn new(pts: i64, payload: impl Into<Bytes>) -> Self {
        Self { pts, payload: payload.into(), marker: false }
    }
}

/// Why a speaker could not be reached or a line ended. Messages come from the
/// protocol crates and never carry a credential ([`crate::SourceSpec`]'s
/// redaction is used for every address).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TalkError {
    /// The source has no speaker (no backchannel in its answer, not a camera
    /// that has one).
    #[error("no speaker: {0}")]
    NoSpeaker(String),
    /// The speaker could not be reached.
    #[error("unreachable: {0}")]
    Unreachable(String),
    /// The speaker refused our credentials.
    #[error("authentication refused")]
    Auth,
    /// The speaker rations its sessions, or it is in use (RTSP 453, 461).
    #[error("busy: {0}")]
    Busy(String),
    /// The speaker turned the request down (a 4XX).
    #[error("declined: {0}")]
    Declined(String),
    /// What was asked is not something this build can do.
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// No format the speaker takes can be made of the input.
    #[error("no format in common: the speaker takes {speaker:?}, the input is {input:?}")]
    NoFormat {
        /// What the speakers of the stream take.
        speaker: Vec<String>,
        /// What the input can be.
        input: Vec<String>,
    },
    /// A newer line on the same speaker replaced this one (`takeover=replace`).
    #[error("taken over by a newer line")]
    TakenOver,
    /// A bound was reached (lines, duration).
    #[error("limit: {0}")]
    Limit(String),
    /// The speaker did not answer within the open timeout.
    #[error("no answer within {0:?}")]
    TimedOut(Duration),
    /// The line was stopped (by its owner, by the stream's end).
    #[error("stopped")]
    Stopped,
}

/// Why a frame was not queued.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TalkSendError {
    /// A frame with no payload.
    #[error("empty frame")]
    Empty,
    /// A frame larger than the whole queue could ever hold.
    #[error("frame of {size} bytes exceeds the line's queue of {limit}")]
    TooLarge {
        /// The frame's cost.
        size: usize,
        /// The queue's bound in bytes.
        limit: usize,
    },
    /// The line ended; nothing is accepted any more.
    #[error("line ended: {0}")]
    Ended(TalkError),
}

/// What [`Talker::open`] is given besides the format.
#[derive(Debug, Clone)]
pub struct TalkOpen {
    /// Fires when the line is abandoned (a newer line took the speaker over,
    /// the open timed out, the stream went): the open must end within a
    /// second of it and leave nothing running.
    pub cancel: CancellationToken,
    /// The bound of the line's queue ([`Limits::talk`]): the line the talker
    /// makes is made with [`Self::line`].
    pub budget: QueueBudget,
    pub(crate) counters: Arc<crate::stream::ConsumerStats>,
}

impl TalkOpen {
    /// The two ends of a line bounded as the limits say: the talker keeps the
    /// [`TalkReceiver`] and drains it into its session, and returns the
    /// [`TalkLine`].
    pub fn line(&self) -> (TalkLine, TalkReceiver) {
        TalkLine::channel_counted(self.budget, self.counters.clone())
    }

    /// An open for a talker's own tests, with its own counters.
    pub fn standalone(budget: QueueBudget, cancel: CancellationToken) -> Self {
        Self { cancel, budget, counters: Arc::new(crate::stream::ConsumerStats::default()) }
    }
}

/// A speaker, reached through a source driver ([`crate::SourceDriver::talker`])
/// and never through a running source: it connects on demand and leaves when
/// idle. Implemented by the protocol crates.
///
/// A talker never logs or returns the source's address raw: an error message
/// names it through [`crate::SourceSpec`]'s redaction.
pub trait Talker: Send + Sync + 'static {
    /// What the speaker takes, in its order of preference, probed. The core
    /// caches the answer per source ([`TalkLimits::probe_cache`]; a
    /// [`TalkError::NoSpeaker`] for [`TalkLimits::negative_cache`], so that a
    /// camera with no speaker is not asked again and again), so an
    /// implementation need not.
    fn formats(&self, cancel: CancellationToken) -> BoxFuture<'static, Result<Vec<TalkFormat>, TalkError>>;

    /// Opens the line in one of the formats [`Self::formats`] listed. Frames
    /// sent through the returned line reach the speaker until it is dropped
    /// (then the session ends within a second) or the speaker ends it
    /// ([`TalkLine::ended`]). A failed open leaves nothing behind.
    fn open(&self, format: TalkFormat, open: TalkOpen) -> BoxFuture<'static, Result<TalkLine, TalkError>>;
}

/// The hub's turning of one sound into another: the core cannot decode or
/// encode, so the binary installs one ([`crate::Hub::set_talk_adapter`],
/// `oxrtc-talk`). Without one an input is accepted only in the speaker's own
/// format.
pub trait TalkAdapter: Send + Sync + 'static {
    /// Whether `input` can be turned into `speaker`.
    fn accepts(&self, input: &TalkFormat, speaker: &TalkFormat) -> bool;

    /// A converter of `input` frames into `speaker` frames.
    fn converter(&self, input: &TalkFormat, speaker: &TalkFormat) -> Result<Box<dyn TalkConverter>, TalkError>;
}

/// What a converter reports besides frames: shown in the line's listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ConverterStats {
    /// Packets of the input that were lost and made up (packet-loss concealment).
    pub concealed: u64,
    /// Packets that arrived too late to be used.
    pub late: u64,
    /// The peak of the last 100 ms, 0 to 32767 (a level meter).
    pub peak: u16,
}

/// One line's converter, owned by the line's task: frames of the input go in,
/// frames of the speaker's format come out, paced (a file decoded faster than
/// real time is held back, a live microphone is not delayed).
pub trait TalkConverter: Send + 'static {
    /// Takes one frame of the input.
    fn push(&mut self, frame: TalkFrame, now: Instant) -> Result<(), TalkError>;

    /// The next frame for the speaker, when it is due. Pending while the
    /// converter has none (it may sleep until one is due, or wait for a
    /// process's output). **Cancel-safe**: dropping the future loses nothing.
    fn next(&mut self) -> BoxFuture<'_, Result<TalkFrame, TalkError>>;

    /// What it has counted.
    fn stats(&self) -> ConverterStats;
}

/// How a newer line on a speaker that is in use is treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TalkTakeover {
    /// The newest wins: the older line ends with [`TalkError::TakenOver`], as
    /// go2rtc's play stops the previous playback.
    #[default]
    Replace,
    /// The second is refused with [`TalkError::Busy`].
    Refuse,
}

impl TalkTakeover {
    /// Its name in the configuration and in a request (`takeover=`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Replace => "replace",
            Self::Refuse => "refuse",
        }
    }

    /// Reads `replace` or `refuse`.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "replace" => Some(Self::Replace),
            "refuse" => Some(Self::Refuse),
            _ => None,
        }
    }
}

/// What a line is for: it sets the duration bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TalkKind {
    /// Someone speaks now (a browser's microphone): [`TalkLimits::max_duration_live`].
    #[default]
    Live,
    /// A file, a live stream or a text played on the camera: [`TalkLimits::max_duration_play`].
    Playback,
}

/// What a caller asks of [`Stream::open_talk`](crate::Stream::open_talk).
#[derive(Debug, Clone, Default)]
pub struct TalkWant {
    /// The formats the input can be, in its order of preference. Empty: the
    /// input is produced in whatever the speaker takes (an FFmpeg that
    /// encodes to order), and the first speaker format is used.
    pub inputs: Vec<TalkFormat>,
    /// What the line is for.
    pub kind: TalkKind,
    /// The takeover policy of this request, the limits' when `None`.
    pub takeover: Option<TalkTakeover>,
    /// Only the source at this position of the stream (go2rtc picks the
    /// stream's first speaker; a request may name one), any when `None`.
    pub source: Option<usize>,
}

impl TalkWant {
    /// A live input that can be any of `inputs`.
    pub fn live(inputs: Vec<TalkFormat>) -> Self {
        Self { inputs, kind: TalkKind::Live, takeover: None, source: None }
    }

    /// A playback whose sound is made in what the speaker takes.
    pub fn playback() -> Self {
        Self { inputs: Vec::new(), kind: TalkKind::Playback, takeover: None, source: None }
    }
}

/// The bounds of talk ([`Limits::talk`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TalkLimits {
    /// Lines open at once in the hub (0 turns talk off).
    pub max_total: usize,
    /// What one line's queue holds, on both sides of the converter: beyond
    /// it a line loses its OLDEST frames, which it counts.
    pub queue: QueueBudget,
    /// How long a [`TalkKind::Live`] line lasts at most.
    pub max_duration_live: Duration,
    /// How long a [`TalkKind::Playback`] line lasts at most.
    pub max_duration_play: Duration,
    /// How long a line may go without a frame before its speaker session is
    /// closed (the next frame opens it again).
    pub idle_timeout: Duration,
    /// How long a probe or an open may take before it is abandoned.
    pub open_timeout: Duration,
    /// How long a source's formats are kept.
    pub probe_cache: Duration,
    /// How long "this source has no speaker" is kept.
    pub negative_cache: Duration,
    /// The policy when a speaker is in use.
    pub takeover: TalkTakeover,
}

impl Default for TalkLimits {
    fn default() -> Self {
        Self {
            max_total: 8,
            queue: QueueBudget { max_bytes: 64 * 1024, max_age: Duration::from_millis(500) },
            max_duration_live: Duration::from_secs(30 * 60),
            max_duration_play: Duration::from_secs(60 * 60),
            idle_timeout: Duration::from_secs(20),
            open_timeout: Duration::from_secs(10),
            probe_cache: Duration::from_secs(60),
            negative_cache: Duration::from_secs(10 * 60),
            takeover: TalkTakeover::Replace,
        }
    }
}

#[cfg(test)]
#[path = "talk_tests.rs"]
mod tests;
