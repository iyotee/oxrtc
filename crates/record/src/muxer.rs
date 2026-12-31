//! What writes a segment's bytes: the fragmented MP4 writer of `oxrtc-mp4`
//! or the MPEG-TS writer of `oxrtc-mpegts`, behind what the segmenter asks of
//! either: frames in, parts out.
//!
//! The two differ in how the segments of a run follow each other. A
//! fragmented MP4 segment is a file of its own: its own writer, its times from
//! zero. MPEG-TS segments are one transport stream cut in files: one writer
//! for the run, whose times and continuity counters go on, so that the files
//! put end to end are a stream a decoder reads through (MediaMTX 1.21.3 keeps
//! the times going the same way), and each file starts with the program
//! tables, so that it also plays alone.

use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, Frame, MediaKind, TrackInfo};
use oxrtc_mp4::{Fragmenting, Mp4Error, Options, Writer};
use oxrtc_mpegts::{MuxOptions, StreamMux};

use crate::section::{Format, RecordSettings};
use crate::sink::Part;

/// The longest the tables of a transport stream go without being written
/// again: the limit of the DVB measurement guidelines (TR 101 290). They also
/// come before every keyframe.
const TABLES_EVERY_MS: u32 = 500;
/// The most a track's latest frame is taken to last, when the end of a
/// segment is not the next one's keyframe.
const LAST_FRAME_MAX: Duration = Duration::from_secs(1);

/// Why no writer can be made of a track list.
#[derive(Debug)]
pub(crate) enum Refused {
    /// A track's configuration has not come yet.
    MissingConfig,
    /// The tracks cannot be written, and why.
    Unsupported(String),
}

/// The writer of one segment (fragmented MP4) or of one run (MPEG-TS).
#[derive(Debug, Clone)]
pub(crate) enum Muxer {
    Fmp4(Box<Writer>),
    Ts(Box<TsParts>),
}

fn ts_options() -> MuxOptions {
    MuxOptions { pat_period_ms: TABLES_EVERY_MS, ..MuxOptions::default() }
}

/// An AAC track whose configuration has not been told: a later track list
/// carries it.
fn waits_for_config(track: &TrackInfo) -> bool {
    track.codec == Codec::Aac && !matches!(track.params, CodecParams::Aac { .. })
}

impl Muxer {
    /// Whether `format` can hold `track`.
    pub(crate) fn supports(format: Format, track: &TrackInfo) -> bool {
        match format {
            Format::Fmp4 => oxrtc_mp4::supported(track),
            Format::MpegTs => waits_for_config(track) || StreamMux::supports(track, &ts_options()),
        }
    }

    /// A writer of `tracks`, each [`Self::supports`]ed.
    pub(crate) fn new(tracks: &[TrackInfo], settings: &RecordSettings) -> Result<Self, Refused> {
        match settings.format {
            Format::Fmp4 => {
                let options = Options { fragmenting: Fragmenting::Duration(settings.part), ..Options::default() };
                match Writer::new(tracks, options) {
                    Ok(writer) => Ok(Self::Fmp4(Box::new(writer.with_max_fragment_bytes(settings.max_part_bytes)))),
                    Err(Mp4Error::MissingConfig(_)) => Err(Refused::MissingConfig),
                    Err(error) => Err(Refused::Unsupported(error.to_string())),
                }
            }
            Format::MpegTs => {
                if tracks.iter().any(waits_for_config) {
                    return Err(Refused::MissingConfig);
                }
                let mux = StreamMux::new(tracks, ts_options()).map_err(|e| Refused::Unsupported(e.to_string()))?;
                Ok(Self::Ts(Box::new(TsParts::new(mux, tracks, settings))))
            }
        }
    }

    /// What a segment's file starts with before its parts: `ftyp` and `moov`;
    /// nothing for MPEG-TS, whose first part starts with the tables.
    pub(crate) fn init_segment(&self) -> Bytes {
        match self {
            Self::Fmp4(writer) => writer.init_segment().clone(),
            Self::Ts(_) => Bytes::new(),
        }
    }

    /// Each track's codec string.
    pub(crate) fn codecs(&self) -> Vec<String> {
        match self {
            Self::Fmp4(writer) => writer.codecs().to_vec(),
            Self::Ts(ts) => ts.codecs.clone(),
        }
    }

    /// Whether the next segment of the run goes on with this writer and its
    /// times.
    pub(crate) fn runs_on(&self) -> bool {
        matches!(self, Self::Ts(_))
    }

    /// Starts the next segment of the run, for a writer that [`Self::runs_on`].
    pub(crate) fn next_segment(&mut self) {
        if let Self::Ts(ts) = self {
            ts.next_segment();
        }
    }

    /// A frame of `track`, `at` from the segment's start. The part it closed,
    /// if it closed one.
    pub(crate) fn push(&mut self, track: usize, frame: &Frame, at: Duration) -> Result<Option<Part>, String> {
        match self {
            Self::Fmp4(writer) => {
                writer.push_decoded(track, frame, frame.decode_time()).map(|f| f.map(part)).map_err(|e| e.to_string())
            }
            Self::Ts(ts) => ts.push(track, frame, at),
        }
    }

    /// The part being filled, closed.
    pub(crate) fn flush(&mut self) -> Result<Option<Part>, String> {
        match self {
            Self::Fmp4(writer) => writer.flush().map(|f| f.map(part)).map_err(|e| e.to_string()),
            Self::Ts(ts) => Ok(ts.take()),
        }
    }

    /// Whether frames wait for their part to be closed.
    pub(crate) fn pending(&self) -> bool {
        match self {
            Self::Fmp4(writer) => writer.pending_samples() > 0,
            Self::Ts(ts) => ts.since.is_some(),
        }
    }
}

fn part(fragment: oxrtc_mp4::Fragment) -> Part {
    Part { bytes: fragment.bytes, sequence: fragment.sequence, independent: fragment.independent, end: fragment.end }
}

/// The packets of a transport stream gathered into parts: closed once they
/// hold `part_ms`, before each keyframe and before they would pass
/// `max_part_mib`, as the fragments of MP4 are. A part is whole packets.
#[derive(Debug, Clone)]
pub(crate) struct TsParts {
    mux: StreamMux,
    codecs: Vec<String>,
    video: Option<usize>,
    length: Duration,
    max: usize,
    buffer: Vec<u8>,
    /// When the part being filled got its first frame; none while it holds
    /// none (the tables alone are not a part).
    since: Option<Duration>,
    independent: bool,
    sequence: u32,
    /// Each track's latest frame in this segment.
    latest: Vec<Option<Duration>>,
    /// Where the latest sample ends, from the segment's start.
    end: Duration,
}

impl TsParts {
    fn new(mux: StreamMux, tracks: &[TrackInfo], settings: &RecordSettings) -> Self {
        Self {
            mux,
            codecs: tracks.iter().map(|t| t.codec.as_str().to_owned()).collect(),
            video: tracks.iter().position(|t| t.kind == MediaKind::Video),
            length: settings.part,
            max: settings.max_part_bytes,
            buffer: Vec::new(),
            since: None,
            independent: false,
            sequence: 0,
            latest: vec![None; tracks.len()],
            end: Duration::ZERO,
        }
    }

    fn next_segment(&mut self) {
        self.since = None;
        self.sequence = 0;
        self.end = Duration::ZERO;
        self.latest.fill(None);
        self.buffer = self.mux.tables().to_vec();
    }

    fn push(&mut self, track: usize, frame: &Frame, at: Duration) -> Result<Option<Part>, String> {
        if frame.data.len() > self.max {
            return Err(format!("a frame of {} bytes is over the part's limit", frame.data.len()));
        }
        let bytes = self.mux.push_decoded(track, frame, frame.decode_time()).map_err(|e| e.to_string())?;
        let key = self.video == Some(track) && frame.keyframe;
        let due = self.since.is_some_and(|since| {
            key || at.saturating_sub(since) >= self.length || self.buffer.len().saturating_add(bytes.len()) > self.max
        });
        let closed = if due { self.take() } else { None };
        if self.since.is_none() {
            self.since = Some(at);
            self.independent = self.video.is_none() || key;
        }
        self.buffer.extend_from_slice(&bytes);
        if let Some(latest) = self.latest.get_mut(track) {
            // Until the next frame says how long this one lasted, it lasts
            // what the one before it did.
            let lasts = latest.replace(at).map_or(Duration::ZERO, |last| at.saturating_sub(last).min(LAST_FRAME_MAX));
            self.end = self.end.max(at.saturating_add(lasts));
        }
        Ok(closed)
    }

    fn take(&mut self) -> Option<Part> {
        self.since.take()?;
        self.sequence = self.sequence.saturating_add(1);
        Some(Part {
            bytes: Bytes::from(std::mem::take(&mut self.buffer)),
            sequence: self.sequence,
            independent: self.independent,
            end: self.end,
        })
    }
}
