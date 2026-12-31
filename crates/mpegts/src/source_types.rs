//! What a [`crate::TsSource`] is given to bound it, what it counts, and what it says.

use bytes::Bytes;
use oxrtc_core::TrackInfo;

use crate::events::{Limits, Refusal};
use crate::program::StreamKind;

/// The reason of [`SourceEvent::Failed`], in MediaMTX 1.21.3's words with the
/// codecs oxrtc reads from MPEG-TS today.
pub const NO_SUPPORTED_CODEC: &str = "the stream doesn't contain any supported codec, which are currently \
H265, H264, Opus, MPEG-4 Audio, G.711";

/// The bounds of one source. Each is a hard limit with a counter in
/// [`SourceCounters`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceLimits {
    /// The demuxer's bounds.
    pub demux: Limits,
    /// How long the stream is read, on its own clock, before the tracks that
    /// have a first frame are announced without the others (1000 ms).
    pub probe_ms: u32,
    /// How long a picture stream that is sending and has given no frame yet
    /// is waited for, on the stream's clock (8000 ms: under the 10 s a source
    /// has to give media).
    pub video_probe_ms: u32,
    /// How many bytes of frames are held while the tracks are not announced
    /// (5 MiB, go2rtc's): past it the tracks that are ready are announced.
    pub probe_bytes: usize,
    /// Largest access unit (16 MiB, the core's frame bound): a longer one is
    /// dropped.
    pub max_au_bytes: usize,
    /// Most NAL units in one access unit (4096).
    pub max_units_per_au: usize,
}

impl Default for SourceLimits {
    fn default() -> Self {
        Self {
            demux: Limits::default(),
            probe_ms: 1000,
            video_probe_ms: 8000,
            probe_bytes: 5 * 1024 * 1024,
            max_au_bytes: crate::MAX_FRAME_BYTES,
            max_units_per_au: 4096,
        }
    }
}

impl SourceLimits {
    /// The limits with every value in its range.
    pub(crate) fn clamped(mut self) -> Self {
        self.max_au_bytes = self.max_au_bytes.clamp(64, crate::MAX_FRAME_BYTES);
        self.max_units_per_au = self.max_units_per_au.clamp(1, 65_536);
        self.probe_bytes = self.probe_bytes.max(1);
        self
    }
}

/// What a source says, in the order it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceEvent {
    /// The tracks, in the order frames name them by index. Said when every
    /// stream of the program has given a first frame or the probe ended, and
    /// again when a stream appears later or the program's streams change (the
    /// indices then are the new ones: the tracks that stay keep their place).
    Tracks(Vec<TrackInfo>),
    /// A track's parameters changed (a new SPS, another AAC configuration):
    /// every frame after this one is under them.
    TrackChanged {
        /// The track.
        track: u8,
        /// What it is now.
        info: TrackInfo,
    },
    /// One access unit or audio frame.
    Frame {
        /// The track's index in the last [`SourceEvent::Tracks`].
        track: u8,
        /// Presentation time in the track's clock rate, from the first time of
        /// the stream (0): never negative, continuous across the wrap of the
        /// 33-bit clock and across a jump of the sender's clock.
        pts: i64,
        /// Decode time of a picture whose PES wrote one, in the same terms.
        dts: Option<i64>,
        /// A decoder can start here: an IDR (H.264) or IRAP (H.265) picture, or
        /// any audio frame. A recovery point is not one (MediaMTX and go2rtc:
        /// IDR only; D168).
        keyframe: bool,
        /// A picture a decoder can start at after a recovery point (an
        /// intra-refresh stream's), which `keyframe` is not.
        recovery_point: bool,
        /// Length-prefixed NAL units (H.264, H.265), the parameter sets of a
        /// keyframe in band; the raw frame otherwise (an AAC access unit, an
        /// Opus packet, G.711 samples).
        data: Bytes,
    },
    /// A track lost packets or the sender's clock jumped: what was being put
    /// together on it was dropped, and a picture track waits for its next
    /// keyframe.
    Discontinuity {
        /// The PID.
        pid: u16,
        /// The sender said so (`discontinuity_indicator`).
        announced: bool,
    },
    /// A stream this version does not read: left out, once per PID. The caller
    /// logs "skipping track {index} (unsupported codec)", MediaMTX's words.
    Skipped {
        /// Its place among the program's streams, from 1.
        index: u8,
        /// Its PID.
        pid: u16,
        /// Its `stream_type`.
        stream_type: u8,
        /// What it carries.
        kind: StreamKind,
    },
    /// A stream of a codec read, but this one cannot be (AAC with a channel
    /// configuration from a program config element, Opus beyond two channels):
    /// left out, with the reason.
    Unreadable {
        /// Its PID.
        pid: u16,
        /// Why.
        reason: &'static str,
    },
    /// The followed program cannot be read (see [`Refusal`]).
    Refused {
        /// The program.
        program: u16,
        /// Why.
        reason: Refusal,
    },
    /// The program has no stream this version reads at all: the reason is
    /// [`NO_SUPPORTED_CODEC`].
    Failed {
        /// Why.
        reason: &'static str,
    },
}

/// What a source has dropped, since it was made (the demuxer counts its own,
/// [`crate::TsSource::demux_counters`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SourceCounters {
    /// Frames given.
    pub frames: u64,
    /// Pictures dropped for waiting for a keyframe (the start, a loss).
    pub waiting_for_keyframe: u64,
    /// Access units with no picture in them (parameter sets alone), dropped.
    pub no_picture: u64,
    /// Access units over `max_au_bytes` or `max_units_per_au`, dropped.
    pub oversize_units: u64,
    /// Bytes of a picture stream before any start code, dropped.
    pub orphan_bytes: u64,
    /// NAL units that were not one (the forbidden bit set), dropped.
    pub bad_nals: u64,
    /// Parameter sets that could not be read, ignored.
    pub bad_parameter_sets: u64,
    /// Frames with no time and none to carry on from, dropped.
    pub untimed: u64,
    /// Bytes of an audio stream that were not a frame, skipped.
    pub audio_garbage_bytes: u64,
    /// Audio frames dropped for what they say (a reserved rate, several raw blocks).
    pub bad_audio_frames: u64,
    /// Times of a frame earlier than the first time of the stream, moved to 0.
    pub early_times: u64,
    /// Frames dropped for `probe_bytes`.
    pub probe_drops: u64,
    /// Jumps of the sender's clock closed.
    pub clock_jumps: u64,
    /// PES of a stream nothing reads.
    pub ignored_pes: u64,
}
