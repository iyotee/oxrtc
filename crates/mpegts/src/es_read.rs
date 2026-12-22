//! An elementary stream read back into the core's frames: the one trait every
//! codec's reader implements, and the one table of what is not read yet.
//!
//! The writer's side is [`crate::es`]. A reader is given each PES of its PID
//! with the times already on the shared axis ([`crate::clock`]) and says, in
//! order, the track it found, the units it completed, or why the stream
//! cannot be read. It does no I/O and owns no clock: the source owns both.

use bytes::Bytes;
use oxrtc_core::TrackInfo;

use crate::program::{StreamInfo, StreamKind};
use crate::source_types::{SourceCounters, SourceLimits};

/// What a PES says of its time, on the shared 90 kHz axis.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) pts: Option<i64>,
    pub(crate) dts: Option<i64>,
}

/// A frame a reader completed. Its time is `pts` (90 kHz, minus the origin the
/// source takes) turned into the track's clock, plus `offset` already in it:
/// the second AAC frame of a PES is one frame after the first, to the sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Unit {
    pub(crate) pts: i64,
    pub(crate) dts: Option<i64>,
    pub(crate) offset: i64,
    pub(crate) keyframe: bool,
    pub(crate) recovery_point: bool,
    pub(crate) data: Bytes,
}

/// What a reader says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Out {
    /// The track, when it is first known and each time it changes: always
    /// before the first unit that is under it.
    Track(TrackInfo),
    /// A frame.
    Unit(Unit),
    /// The stream cannot be read: nothing more is asked of the reader.
    Unreadable(&'static str),
}

/// One elementary stream's reader.
pub(crate) trait EsReader: std::fmt::Debug + Send {
    /// Takes the next PES of the stream: its payload and its time.
    fn push(&mut self, stamp: Stamp, data: &[u8], out: &mut Vec<Out>, tally: &mut SourceCounters);

    /// The stream ends: what is held is completed.
    fn finish(&mut self, out: &mut Vec<Out>, tally: &mut SourceCounters);

    /// Packets were lost: what the PES already given made is completed (a PES
    /// is given whole or not at all), what is half of a frame is dropped, and
    /// what follows is read as the start of something new.
    fn reset(&mut self, out: &mut Vec<Out>, tally: &mut SourceCounters);
}

/// What a stream is read as.
pub(crate) enum Build {
    /// A reader for it.
    Read(Box<dyn EsReader>),
    /// Nothing reads it yet.
    Skip,
}

/// What no reader reads yet, named by what the stream carries. F30 turns an
/// entry into a reader by deleting its line here and adding its arm to
/// [`build`]: nothing else decides whether a stream is read.
const UNSUPPORTED: &[(StreamKind, &str)] = &[
    (StreamKind::Mpeg1Video, "MPEG-1 video"),
    (StreamKind::Mpeg2Video, "MPEG-2 video"),
    (StreamKind::Mpeg4Video, "MPEG-4 video"),
    (StreamKind::Av1, "AV1"),
    (StreamKind::MpegAudio, "MPEG audio"),
    (StreamKind::Ac3, "AC-3"),
    (StreamKind::Eac3, "E-AC-3"),
    (StreamKind::Dts, "DTS"),
    (StreamKind::Klv, "KLV"),
    (StreamKind::Metadata, "metadata"),
    (StreamKind::Subtitle, "subtitles or teletext"),
    (StreamKind::Other, "an unknown stream type"),
];

/// Why a stream is not read, or `None` when it is.
pub fn unsupported_codec(stream: &StreamInfo) -> Option<&'static str> {
    UNSUPPORTED.iter().find(|(kind, _)| *kind == stream.kind).map(|(_, what)| *what)
}

/// The reader of a stream.
pub(crate) fn build(stream: &StreamInfo, limits: &SourceLimits) -> Build {
    if unsupported_codec(stream).is_some() {
        return Build::Skip;
    }
    match stream.kind {
        StreamKind::H264 => Build::Read(Box::new(crate::h26x_au::H26x::h264(limits))),
        StreamKind::H265 => Build::Read(Box::new(crate::h26x_au::H26x::h265(limits))),
        StreamKind::AacAdts => Build::Read(Box::new(crate::aac_read::Adts::new())),
        StreamKind::AacLatm => Build::Read(Box::new(crate::aac_read::Latm::new())),
        StreamKind::Opus => Build::Read(Box::new(crate::audio_read::Opus::new(stream))),
        StreamKind::Pcma => Build::Read(Box::new(crate::audio_read::G711::new(true))),
        StreamKind::Pcmu => Build::Read(Box::new(crate::audio_read::G711::new(false))),
        _ => Build::Skip,
    }
}

/// An audio stream's time: the last PES that had one, and how far the frames
/// since are from it, in the track's clock.
#[derive(Debug, Default)]
pub(crate) struct Timeline {
    anchor: Option<i64>,
    offset: i64,
}

impl Timeline {
    /// A PES with a time starts a new run.
    pub(crate) fn start(&mut self, pts: i64) {
        self.anchor = Some(pts);
        self.offset = 0;
    }

    /// The time of the next frame, `length` in the track's clock; `None` when
    /// no time was ever given.
    pub(crate) fn next(&mut self, length: i64) -> Option<(i64, i64)> {
        let at = (self.anchor?, self.offset);
        self.offset = self.offset.saturating_add(length);
        Some(at)
    }

    /// Back to nothing known.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timeline_counts_frames_from_the_last_time() {
        let mut t = Timeline::default();
        assert_eq!(t.next(1024), None);
        t.start(90_000);
        assert_eq!(t.next(1024), Some((90_000, 0)));
        assert_eq!(t.next(1024), Some((90_000, 1024)));
        t.start(95_000);
        assert_eq!(t.next(1024), Some((95_000, 0)));
    }
}
