//! What the reader is given to bound it, what it counts, and what it says.

use std::time::Duration;

use oxrtc_core::{Frame, TrackInfo};

use crate::amf;
use crate::error::Refusal;

/// The bounds of one reader. Each is a hard limit with a counter in
/// [`Counters`].
#[derive(Debug, Clone)]
pub struct Limits {
    /// Largest tag body read: the sink's `max_frame_bytes`. A larger tag is
    /// skipped as it passes, never buffered.
    pub max_tag_bytes: usize,
    /// How long, from the first tag, the reader waits for the second track
    /// before it announces the first (5 s, go2rtc's wait). A caller that has
    /// the metadata or the header flags saying what to expect does not wait
    /// for what they rule out.
    pub probe_timeout: Duration,
    /// Bytes of frames held while the tracks are not yet announced: beyond
    /// it the tracks found are announced, never more frames are held.
    pub max_probe_bytes: usize,
    /// The same bound in frames: each held frame keeps the read it is a slice
    /// of alive, so many tiny ones cost far more than their bytes.
    pub max_probe_frames: usize,
    /// Largest data offset a file header may ask the reader to skip.
    pub max_header_offset: u32,
    /// Tags of an unknown type in a row before the stream is given up.
    pub max_unknown_tags: u32,
    /// How far back a timestamp may go and still be a reordering of the two
    /// tracks rather than the publisher restarting its clock (milliseconds).
    pub reorder_ms: u32,
    /// The bounds of an `onMetaData` script tag.
    pub amf: amf::Limits,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_tag_bytes: 16 * 1024 * 1024,
            probe_timeout: Duration::from_secs(5),
            max_probe_bytes: 8 * 1024 * 1024,
            max_probe_frames: 1024,
            max_header_offset: 64 * 1024,
            max_unknown_tags: 64,
            reorder_ms: 3000,
            amf: amf::Limits::default(),
        }
    }
}

/// What the reader has counted. None of it is an error: a stream goes on
/// after each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Tags read, of any kind.
    pub tags: u64,
    /// Frames given out.
    pub frames: u64,
    /// Tags over [`Limits::max_tag_bytes`], skipped.
    pub oversize_tags: u64,
    /// Tags of a type FLV does not define, skipped.
    pub unknown_tags: u64,
    /// Encrypted (filtered) tags, skipped.
    pub filtered_tags: u64,
    /// Tags too short for their own header, skipped.
    pub short_tags: u64,
    /// A `PreviousTagSize` that is not the size of the tag before it.
    pub previous_size_mismatches: u64,
    /// Frames of a codec that is refused by name, dropped.
    pub refused_frames: u64,
    /// Frames that came before their track's sequence header, dropped.
    pub frames_before_header: u64,
    /// Video frames that came before the first keyframe, dropped.
    pub frames_before_keyframe: u64,
    /// Frames whose bytes are not what their codec says (NAL lengths that do
    /// not add up), dropped.
    pub invalid_frames: u64,
    /// Sequence headers that could not be read, ignored.
    pub bad_headers: u64,
    /// Script tags that were not readable AMF, ignored.
    pub bad_scripts: u64,
    /// Times the publisher's clock went back by more than the reordering
    /// allowance, and the timeline went on from where it was.
    pub timestamp_resets: u64,
    /// Audio frames whose rate or channels differ from the track's, dropped.
    pub audio_mismatches: u64,
}

/// What an `onMetaData` says that a reader uses. Everything is optional:
/// Dahua sends no `videocodecid`, Reolink no `stereo`, OpenIPC nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Metadata {
    /// `width` in pixels.
    pub width: Option<u32>,
    /// `height` in pixels.
    pub height: Option<u32>,
    /// `framerate` (some encoders write `videoframerate`).
    pub frame_rate: Option<f64>,
    /// `videocodecid` as sent: a number (7), or the FourCC of enhanced FLV.
    pub video_codec_id: Option<f64>,
    /// `audiocodecid` as sent.
    pub audio_codec_id: Option<f64>,
    /// `audiosamplerate` in Hz.
    pub audio_sample_rate: Option<f64>,
    /// `stereo`.
    pub stereo: Option<bool>,
    /// `duration` in seconds (0 for a live stream).
    pub duration: Option<f64>,
    /// `encoder`, cut to 128 characters.
    pub encoder: Option<String>,
    /// Whether the metadata names any video property.
    pub names_video: bool,
    /// Whether the metadata names any audio property.
    pub names_audio: bool,
}

/// What the reader says, in the order the stream gives it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Event {
    /// The tracks of the stream, once: before any [`Event::Frame`]. A frame's
    /// `track` is an index into this list.
    Tracks(Vec<TrackInfo>),
    /// The tracks again, in the same order with the same indexes: a track
    /// appeared late (Reolink sends its audio header after the first
    /// keyframe) or a sequence header carried other parameters.
    TracksChanged(Vec<TrackInfo>),
    /// One access unit. H.264 and H.265 are length-prefixed on four bytes,
    /// whatever the stream's own prefix size.
    Frame(Frame),
    /// An `onMetaData` tag.
    Metadata(Metadata),
    /// A codec the stream carries is refused by name; the others go on.
    Refused(Refusal),
    /// The stream ended.
    End,
}
