//! Read-only views of the hub, for an API to serialize.

use std::time::{Duration, SystemTime};

use crate::gap::{ForcedGap, GapCause};
use crate::media::TrackInfo;
use crate::queue::ConsumerClass;

/// Where a source stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceState {
    /// Not running: nobody needs it.
    Idle,
    /// Connecting (attempt 0 is the first).
    Connecting {
        /// Failed attempts so far.
        attempt: u32,
    },
    /// Waiting for the gate of its stream to wake what it reads
    /// ([`crate::gate`]): not a failure, and the attempt has not started.
    Waking {
        /// Failed attempts so far.
        attempt: u32,
    },
    /// Delivering media.
    Running,
    /// A client publishes into it ([`crate::Ingest`]): its media is the
    /// client's, nothing here runs it.
    Publishing,
    /// Waiting before the next attempt.
    Retrying {
        /// Failed attempts so far.
        attempt: u32,
        /// Why the last one failed.
        error: String,
    },
    /// Stopped for a reason retrying cannot fix.
    Failed {
        /// The reason.
        error: String,
    },
}

impl SourceState {
    /// A one-word name.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting { .. } => "connecting",
            Self::Waking { .. } => "waking",
            Self::Running => "running",
            Self::Publishing => "publishing",
            Self::Retrying { .. } => "retrying",
            Self::Failed { .. } => "failed",
        }
    }
}

/// Longest text of a [`SourceDetail`] kept, in characters.
pub const MAX_DETAIL_TEXT: usize = 64;

/// What a source says of its own connection, polled when the stream is
/// listed: the core knows no protocol, so these are words and counters any
/// driver may fill in, and a driver that has nothing to say reports none.
/// Nothing in it may carry a credential (a peer is an address, a protocol and
/// a transport are fixed names).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceDetail {
    /// The peer's address as connected (`192.168.1.10:554`).
    pub peer: Option<String>,
    /// The protocol and how it is carried, in go2rtc's words (`rtsp+tcp`).
    pub protocol: Option<String>,
    /// How the media is carried alone (`tcp`, `udp`).
    pub transport: Option<String>,
    /// Media packets received on the current connection.
    pub packets: u64,
    /// Media packets the peer sent that never arrived, by their sequence
    /// numbers, on the current connection.
    pub lost: u64,
    /// Control packets the peer sent beside its media (a camera's sender
    /// reports), on the current connection.
    pub control_packets: u64,
    /// The interarrival jitter of the media (RFC 3550, 6.4.1), in microseconds:
    /// zero until two packets have come.
    pub jitter_us: u64,
    /// What the reorder buffer of a source read over UDP has counted on the
    /// current connection; none for any other transport (F13C2).
    pub udp: Option<UdpDetail>,
    /// Why the current connection is not carried the way the source first
    /// tried, when it is not: the automatic transport's switch from UDP to TCP
    /// (`udp: no packet in 3000 ms`); none otherwise (F13C3).
    pub fallback: Option<String>,
}

/// What a UDP source's reorder buffer has done on the current connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UdpDetail {
    /// Packets that came after a later one and were put back in order.
    pub reordered: u64,
    /// Packets that came twice.
    pub duplicate: u64,
    /// Packets that came after their gap was given up.
    pub late: u64,
    /// Datagrams dropped for not being the stream's: another sender, another
    /// SSRC, not RTP.
    pub dropped: u64,
}

impl SourceDetail {
    /// The same detail with its texts cut to [`MAX_DETAIL_TEXT`] characters
    /// and any control character replaced by a space: what the hub keeps of
    /// what a driver reports.
    pub fn bounded(mut self) -> Self {
        for text in [&mut self.peer, &mut self.protocol, &mut self.transport, &mut self.fallback] {
            if let Some(value) = text.as_mut() {
                *value = value.chars().take(MAX_DETAIL_TEXT).map(|c| if c.is_control() { ' ' } else { c }).collect();
            }
        }
        self
    }
}

/// One stream.
#[derive(Debug, Clone)]
pub struct StreamSnapshot {
    /// Its name.
    pub name: String,
    /// Its sources, in order.
    pub sources: Vec<SourceSnapshot>,
    /// Its consumers.
    pub consumers: Vec<ConsumerSnapshot>,
}

/// One source of a stream.
#[derive(Debug, Clone)]
pub struct SourceSnapshot {
    /// The source, redacted.
    pub url: String,
    /// Its state.
    pub state: SourceState,
    /// Its tracks on the current connection.
    pub tracks: Vec<TrackInfo>,
    /// Frames received per track on the current connection, same order as `tracks`.
    pub track_frames: Vec<u64>,
    /// Frames published since the stream was created.
    pub frames: u64,
    /// Bytes published since the stream was created.
    pub bytes: u64,
    /// Frames refused as malformed or oversized.
    pub rejected: u64,
    /// Consumers and probes holding it.
    pub demand: usize,
    /// Failed attempts since the stream was created.
    pub failures: u64,
    /// Why the last attempt failed, until a run delivered media again.
    pub last_error: Option<String>,
    /// How long ago its last frame arrived, on the current connection.
    pub last_frame_age: Option<Duration>,
    /// For an alias ([`crate::local`]), the stream it names: every field
    /// above is then the source it reads there, its tracks those it passes.
    pub reads: Option<String>,
    /// For a source that has a speaker ([`crate::SourceDriver::talker`]),
    /// what it takes and whether a line is open to it.
    pub talk: Option<TalkSourceSnapshot>,
    /// What the source says of its connection while it runs
    /// ([`crate::SourceDriver::detail`]); none when it is not connected or
    /// has nothing to say.
    pub detail: Option<SourceDetail>,
    /// For a source a client publishes into ([`crate::publisher`]) while one
    /// does: who.
    pub publisher: Option<crate::publisher::PublisherSnapshot>,
    /// While a slate runs on it, or the operator set a maintenance slate
    /// ([`crate::Hub::force_gap`]): what it is. In that case `tracks` are the
    /// slate's, not the source's.
    pub gap: Option<GapSnapshot>,
}

impl SourceSnapshot {
    /// Whether this source delivers its own media now: it runs and no slate
    /// stands in for it (a maintenance slate on a healthy source is not that
    /// source being away).
    pub fn delivers(&self) -> bool {
        matches!(self.state, SourceState::Running | SourceState::Publishing)
            && !self.gap.as_ref().is_some_and(|gap| gap.active && gap.cause != GapCause::Forced)
    }

    /// Whether a slate runs on it now.
    pub fn slate_active(&self) -> bool {
        self.gap.as_ref().is_some_and(|gap| gap.active)
    }
}

impl StreamSnapshot {
    /// MediaMTX's `online`: a real source delivers its media.
    pub fn online(&self) -> bool {
        self.sources.iter().any(SourceSnapshot::delivers)
    }

    /// MediaMTX's `available`: the stream has tracks to read, a slate's
    /// included.
    pub fn available(&self) -> bool {
        self.online() || self.sources.iter().any(SourceSnapshot::slate_active)
    }
}

/// A source's slate ([`SourceSnapshot::gap`], F24).
#[derive(Debug, Clone)]
pub struct GapSnapshot {
    /// Whether a slate runs now (a maintenance slate set while nobody reads
    /// the stream does not: it starts with the next reader).
    pub active: bool,
    /// Why it runs: its cause, or `Forced` for a maintenance slate not yet
    /// running.
    pub cause: GapCause,
    /// When the source went away (when the maintenance slate was set), while
    /// it runs.
    pub since: Option<SystemTime>,
    /// Slate frames published, their bytes, and slates begun, since the
    /// stream was created: never counted as the source's `frames`, `bytes`.
    pub frames: u64,
    /// Their bytes.
    pub bytes: u64,
    /// Slates begun.
    pub runs: u64,
    /// The maintenance slate set on the stream, when there is one.
    pub forced: Option<ForcedGap>,
}

/// One consumer of a stream.
#[derive(Debug, Clone)]
pub struct ConsumerSnapshot {
    /// Unique within the stream.
    pub id: u64,
    /// `webrtc`, `rtsp`, `preload`, `internal`...
    pub kind: String,
    /// The peer's address, when the protocol knows it.
    pub remote: Option<String>,
    /// The `User-Agent` of its request, when it sent one.
    pub user_agent: Option<String>,
    /// The queue budget it reads with: what a reader's `queue=` got it.
    pub class: ConsumerClass,
    /// Frames delivered.
    pub frames: u64,
    /// Bytes delivered.
    pub bytes: u64,
    /// Frames lost because the consumer fell behind its queue budget
    /// ([`crate::queue`]).
    pub dropped: u64,
    /// For a talk line (kind `talk/<origin>`, [`crate::talk`]), what it is.
    pub talk: Option<TalkSnapshot>,
    /// For a consumer the server pushes to ([`crate::push`]): the protocol.
    pub protocol: Option<String>,
    /// And the destination, redacted.
    pub url: Option<String>,
}

/// Where a talk line stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TalkState {
    /// Its speaker's session is being opened.
    Opening = 0,
    /// Frames reach the speaker.
    Open = 1,
    /// No frame for the idle timeout: the speaker's session is closed and
    /// the next frame opens it again.
    Idle = 2,
    /// Over.
    Ended = 3,
}

impl TalkState {
    pub(crate) fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Opening,
            1 => Self::Open,
            2 => Self::Idle,
            _ => Self::Ended,
        }
    }

    /// A one-word name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Opening => "opening",
            Self::Open => "open",
            Self::Idle => "idle",
            Self::Ended => "ended",
        }
    }
}

/// One talk line, as a consumer of its stream.
#[derive(Debug, Clone)]
pub struct TalkSnapshot {
    /// The source whose speaker it feeds, redacted.
    pub source: String,
    /// The format of what it is given.
    pub input: String,
    /// The format the speaker takes.
    pub speaker: String,
    /// Where it stands.
    pub state: TalkState,
    /// Packets given to the speaker's session.
    pub packets_out: u64,
    /// Bytes given to it.
    pub bytes_out: u64,
    /// Packets lost between the converter and the speaker's session.
    pub dropped_out: u64,
    /// The converter's counts (concealed packets, late packets, level).
    pub converter: crate::talk::ConverterStats,
}

/// What a source's speaker is, as last probed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TalkSourceSnapshot {
    /// Whether the speaker was asked and answered (a speaker or none) and the
    /// answer is kept.
    pub probed: bool,
    /// What it takes, in its order (`pcma/8000`).
    pub formats: Vec<String>,
    /// Why there are no formats, when the last probe found none.
    pub reason: Option<String>,
    /// Whether a line is open to it now.
    pub line: bool,
}
