//! What `record:` says, as the recorders take it: the settings of one stream
//! ([`RecordSettings`]), what a stream's entry changes of them
//! ([`RecordOverrides`]) and the whole section ([`RecordSection`]).
//!
//! MediaMTX 1.21.3 has the same keys per path (`record`, `recordPath`,
//! `recordFormat`, `recordPartDuration`, `recordMaxPartSize`,
//! `recordSegmentDuration`, `recordDeleteAfter`); go2rtc 1.9.15 has no
//! recorder.

use std::time::Duration;

use crate::select::Selector;

const MIB: usize = 1024 * 1024;

/// The default `record.path`: MediaMTX's own, so that either server reads the
/// other's tree.
pub const DEFAULT_PATH: &str = "./recordings/%path/%Y-%m-%d_%H-%M-%S-%f_%z";
/// The default `record.part_ms` (MediaMTX's `recordPartDuration`).
pub const DEFAULT_PART: Duration = Duration::from_secs(1);
/// The shortest and longest `record.part_ms`.
pub const PART_RANGE_MS: (u64, u64) = (100, 10_000);
/// The default and largest `record.max_part_mib`: the fragment cap of
/// `oxrtc-mp4`'s writer.
pub const MAX_PART_MIB: usize = oxrtc_mp4::MAX_FRAGMENT_BYTES / MIB;
/// The default `record.segment_seconds`.
pub const DEFAULT_SEGMENT: Duration = Duration::from_secs(600);
/// The shortest and longest `record.segment_seconds`: the longest is what
/// the 32-bit millisecond duration of `mvhd` holds with room (MediaMTX's too).
pub const SEGMENT_RANGE_SECONDS: (u64, u64) = (10, 86_400);
/// The longest `record.delete_after_seconds`: a year.
pub const MAX_DELETE_AFTER_SECONDS: u64 = 31_536_000;
/// The largest `record.max_stream_mib` and `record.max_total_mib`.
pub const MAX_STORE_MIB: u64 = 16_777_216;
/// The default `record.min_free_mib`.
pub const DEFAULT_MIN_FREE_MIB: u64 = 2048;
/// The largest `record.min_free_mib`.
pub const MAX_MIN_FREE_MIB: u64 = 1_048_576;
/// The default `record.max_streams`: recorders at once.
pub const DEFAULT_MAX_STREAMS: usize = 64;
/// The largest `record.max_streams`.
pub const MAX_MAX_STREAMS: usize = 1024;
/// The longest `record.path`, in bytes.
pub const MAX_PATH_BYTES: usize = 512;

/// The container of the segments (`record.format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    /// Fragmented MP4.
    #[default]
    Fmp4,
    /// MPEG-TS.
    MpegTs,
}

impl Format {
    /// Its name in the file.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fmp4 => "fmp4",
            Self::MpegTs => "mpegts",
        }
    }
}

/// When the operating system is asked to put a segment on the disk
/// (`record.fsync`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fsync {
    /// Never: the system writes back when it does (MediaMTX does the same).
    #[default]
    None,
    /// After each part.
    Part,
    /// When a segment is closed.
    Segment,
}

impl Fsync {
    /// Its name in the file.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Part => "part",
            Self::Segment => "segment",
        }
    }
}

/// How one stream is recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordSettings {
    /// The container.
    pub format: Format,
    /// The path template of the segments.
    pub path: String,
    /// A part is closed once it holds this long: what a crash can lose.
    pub part: Duration,
    /// A part is closed before a frame would take it past this.
    pub max_part_bytes: usize,
    /// A segment is closed at the first keyframe once it holds this long.
    pub segment: Duration,
    /// Segments older than this are deleted; zero keeps them.
    pub delete_after: Duration,
    /// The most the segments of one stream take, in bytes; zero for no bound.
    pub max_stream_bytes: u64,
    /// Durability beyond the system's.
    pub fsync: Fsync,
    /// The tracks recorded, in go2rtc's query notation (`video&audio=aac`);
    /// empty for all of them. Native codecs only: nothing is transcoded.
    pub want: String,
}

impl Default for RecordSettings {
    fn default() -> Self {
        Self {
            format: Format::default(),
            path: DEFAULT_PATH.to_owned(),
            part: DEFAULT_PART,
            max_part_bytes: MAX_PART_MIB * MIB,
            segment: DEFAULT_SEGMENT,
            delete_after: Duration::ZERO,
            max_stream_bytes: 0,
            fsync: Fsync::default(),
            want: String::new(),
        }
    }
}

impl RecordSettings {
    /// The bounds that tie two keys together, said with the keys' names.
    pub fn check(&self) -> Result<(), &'static str> {
        if !self.delete_after.is_zero() && self.delete_after < self.segment {
            return Err("delete_after_seconds is 0 (keep) or at least segment_seconds");
        }
        Ok(())
    }
}

/// What a stream's entry in `record.streams` changes; `None` keeps the
/// section's value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecordOverrides {
    /// `format`.
    pub format: Option<Format>,
    /// `path`.
    pub path: Option<String>,
    /// `part_ms`.
    pub part: Option<Duration>,
    /// `max_part_mib`.
    pub max_part_bytes: Option<usize>,
    /// `segment_seconds`.
    pub segment: Option<Duration>,
    /// `delete_after_seconds`.
    pub delete_after: Option<Duration>,
    /// `max_stream_mib`.
    pub max_stream_bytes: Option<u64>,
    /// `fsync`.
    pub fsync: Option<Fsync>,
    /// `want`.
    pub want: Option<String>,
}

impl RecordOverrides {
    /// `base` with what this entry says over it.
    pub fn over(&self, base: &RecordSettings) -> RecordSettings {
        RecordSettings {
            format: self.format.unwrap_or(base.format),
            path: self.path.clone().unwrap_or_else(|| base.path.clone()),
            part: self.part.unwrap_or(base.part),
            max_part_bytes: self.max_part_bytes.unwrap_or(base.max_part_bytes),
            segment: self.segment.unwrap_or(base.segment),
            delete_after: self.delete_after.unwrap_or(base.delete_after),
            max_stream_bytes: self.max_stream_bytes.unwrap_or(base.max_stream_bytes),
            fsync: self.fsync.unwrap_or(base.fsync),
            want: self.want.clone().unwrap_or_else(|| base.want.clone()),
        }
    }
}

/// `record:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordSection {
    /// `record.enabled`: nothing is recorded unless it is `true`.
    pub enabled: bool,
    /// `record.streams`: which streams record.
    pub streams: Selector,
    /// The settings of a stream whose entry changes nothing.
    pub settings: RecordSettings,
    /// `record.max_total_mib` in bytes; zero for no bound.
    pub max_total_bytes: u64,
    /// `record.min_free_mib` in bytes.
    pub min_free_bytes: u64,
    /// `record.max_streams`: recorders at once.
    pub max_streams: usize,
}

impl Default for RecordSection {
    fn default() -> Self {
        Self {
            enabled: false,
            streams: Selector::default(),
            settings: RecordSettings::default(),
            max_total_bytes: 0,
            min_free_bytes: DEFAULT_MIN_FREE_MIB * 1024 * 1024,
            max_streams: DEFAULT_MAX_STREAMS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_changes_only_what_it_says() {
        let base = RecordSettings::default();
        assert_eq!(RecordOverrides::default().over(&base), base);
        let entry = RecordOverrides { segment: Some(Duration::from_secs(60)), ..RecordOverrides::default() };
        let changed = entry.over(&base);
        assert_eq!(changed.segment, Duration::from_secs(60));
        assert_eq!(changed.part, base.part);
        assert_eq!(changed.path, DEFAULT_PATH);
    }

    #[test]
    fn a_retention_shorter_than_a_segment_is_refused() {
        let mut settings = RecordSettings::default();
        assert_eq!(settings.check(), Ok(()));
        settings.delete_after = DEFAULT_SEGMENT - Duration::from_secs(1);
        assert!(settings.check().is_err());
        settings.delete_after = DEFAULT_SEGMENT;
        assert_eq!(settings.check(), Ok(()));
    }
}
