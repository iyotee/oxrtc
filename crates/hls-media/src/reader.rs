//! [`SegmentReader`], what a playlist engine hands every segment or part to:
//! the container is told from the bytes, the `EXT-X-MAP` init applies to the
//! fragments that follow it, and the frames come out on one media clock
//! ([`crate::clock`]).

use std::fmt;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use oxrtc_core::{MediaKind, TrackInfo};
use oxrtc_hls_playlist::KeyMethod;

use crate::clock::{MediaClock, Source, TrackKey};
use crate::rescale::rescale;
use crate::sniff::{Format, sniff};
use crate::{FragmentEvent, FragmentReader, Init, InitError, MAX_SEGMENT_BYTES, ReadFrame, SkipReason};

/// A segment's key, fetched by the engine.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedKey {
    /// The method of `EXT-X-KEY`.
    pub method: KeyMethod,
    /// The 16 bytes of the key.
    pub key: [u8; 16],
    /// The initialisation vector: the tag's, or the media sequence number.
    pub iv: [u8; 16],
}

impl fmt::Debug for ResolvedKey {
    /// The key is never written out.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedKey").field("method", &self.method).finish_non_exhaustive()
    }
}

/// What the playlist says of the bytes being pushed.
#[derive(Debug, Clone, Default)]
pub struct SegmentCtx {
    /// The segment's media sequence number.
    pub msn: u64,
    /// The part of it, for Low-Latency HLS.
    pub part: Option<u32>,
    /// The init segment of its `EXT-X-MAP`, the bytes themselves.
    pub map: Option<Bytes>,
    /// Its key, when it is encrypted.
    pub key: Option<ResolvedKey>,
    /// `EXT-X-DISCONTINUITY` precedes it.
    pub discontinuity: bool,
    /// Its `EXT-X-PROGRAM-DATE-TIME`.
    pub program_date_time: Option<SystemTime>,
    /// The container of the segments before it: believed only for bytes too
    /// short to tell (a small transport stream part).
    pub hint: Option<Format>,
}

/// A frame on the media clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFrame {
    /// Its index in the last [`Event::Tracks`].
    pub track: u8,
    /// Presentation time on the track's clock rate, from 0 at the start of the
    /// run, never negative.
    pub pts: i64,
    /// Decode time on the same clock, never back on a track.
    pub dts: i64,
    /// The decode time as a duration from the start of the run: what a driver
    /// paces the frames by.
    pub media_time: Duration,
    /// The wall-clock time the playlist gives it (`EXT-X-PROGRAM-DATE-TIME`).
    pub wall: Option<SystemTime>,
    /// A decoder can start here.
    pub keyframe: bool,
    /// Length-prefixed NAL units (H.264, H.265), the raw frame otherwise.
    pub data: Bytes,
}

/// What was in a segment and is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// A part of a fragmented MP4 segment.
    Fragment {
        /// The track id of the init segment, 0 when none was named.
        track_id: u32,
        /// Why.
        reason: SkipReason,
    },
    /// A subtitle segment.
    Subtitles,
    /// A container this version does not read.
    Container(Format),
    /// Encrypted media this version does not decrypt.
    Encrypted,
    /// Fragments before any init segment.
    NoInit,
}

/// What a segment says, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The tracks changed: these are the ones frames index from now on.
    Tracks(Vec<TrackInfo>),
    /// A frame.
    Frame(MediaFrame),
    /// The source's clock started again, announced or not: decoders resync.
    Discontinuity,
    /// Sound and picture of one segment are more than
    /// [`crate::MAX_SKEW`] apart.
    Skew {
        /// How late the sound is on the picture, negative when early.
        audio_late_ms: i64,
    },
    /// Something not read.
    Skipped {
        /// What.
        reason: Skip,
    },
    /// The segment ended inside a sample or a box: what precedes was read.
    Truncated,
}

/// Why nothing of a segment was read. The message never holds its bytes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// Not a container HLS carries.
    #[error("protocol error: the segment is neither MPEG-TS, fragmented MP4, packed audio nor WebVTT")]
    UnknownFormat,
    /// Over [`MAX_SEGMENT_BYTES`].
    #[error("segment of {len} bytes, over {max}")]
    TooLarge {
        /// Its length.
        len: usize,
        /// The bound.
        max: usize,
    },
    /// The init segment does not read.
    #[error("init segment: {0}")]
    Init(#[from] InitError),
}

/// Reads the segments of one rendition, in playlist order.
#[derive(Debug, Default)]
pub struct SegmentReader {
    /// The `EXT-X-MAP` bytes the fragment reader was made from.
    map: Option<Bytes>,
    fragments: Option<FragmentReader>,
    /// By track id, what the init's edit list adds to the times of the track,
    /// on the track's clock.
    edits: Vec<(u32, i64)>,
    /// The tracks last said.
    tracks: Option<Vec<TrackInfo>>,
    clock: MediaClock,
}

impl SegmentReader {
    /// A reader at the start of a run.
    pub fn new() -> Self {
        Self::default()
    }

    /// The tracks frames index, empty before the first [`Event::Tracks`].
    pub fn tracks(&self) -> &[TrackInfo] {
        self.tracks.as_deref().unwrap_or_default()
    }

    /// Reads one segment or part.
    pub fn push(&mut self, data: &Bytes, ctx: &SegmentCtx) -> Result<Vec<Event>, ReadError> {
        if data.len() > MAX_SEGMENT_BYTES {
            return Err(ReadError::TooLarge { len: data.len(), max: MAX_SEGMENT_BYTES });
        }
        if ctx.discontinuity {
            self.clock.announce(ctx.msn);
        }
        if ctx.key.as_ref().is_some_and(|k| k.method != KeyMethod::None) {
            return Ok(vec![Event::Skipped { reason: Skip::Encrypted }]);
        }
        if data.is_empty() {
            return Ok(vec![Event::Truncated]);
        }
        let format = sniff(data).or(ctx.hint.filter(|&h| h == Format::Ts && data.first() == Some(&0x47)));
        match format {
            Some(Format::Cmaf) => self.cmaf(data, ctx),
            Some(Format::WebVtt) => Ok(vec![Event::Skipped { reason: Skip::Subtitles }]),
            Some(other) => Ok(vec![Event::Skipped { reason: Skip::Container(other) }]),
            None => Err(ReadError::UnknownFormat),
        }
    }

    fn cmaf(&mut self, data: &Bytes, ctx: &SegmentCtx) -> Result<Vec<Event>, ReadError> {
        let mut events = Vec::new();
        if let Some(map) = &ctx.map
            && self.map.as_ref() != Some(map)
        {
            let init = Init::parse(map)?;
            self.map = Some(map.clone());
            self.start(&init, &mut events);
        } else if ctx.map.is_none()
            && let Some(end) = moov_end(data)
        {
            // A segment that carries its own init.
            let init = Init::parse(data.get(..end).unwrap_or(data))?;
            self.map = None;
            self.start(&init, &mut events);
        }
        let Some(reader) = self.fragments.as_mut() else {
            events.push(Event::Skipped { reason: Skip::NoInit });
            return Ok(events);
        };
        // The segment's length was checked: the reader's own refusal is the same.
        let read = reader.read(data).map_err(|_| ReadError::TooLarge { len: data.len(), max: MAX_SEGMENT_BYTES })?;
        self.emit(read.events, ctx, &mut events);
        Ok(events)
    }

    /// A fragment reader for `init`, and its tracks if they changed.
    fn start(&mut self, init: &Init, events: &mut Vec<Event>) {
        let reader = FragmentReader::new(init);
        if self.tracks.as_deref() != Some(reader.tracks()) {
            self.tracks = Some(reader.tracks().to_vec());
            events.push(Event::Tracks(reader.tracks().to_vec()));
        }
        self.fragments = Some(reader);
        self.edits = edits(init);
    }

    /// The fragment reader's events with their frames on the media clock.
    fn emit(&mut self, read: Vec<FragmentEvent>, ctx: &SegmentCtx, events: &mut Vec<Event>) {
        // Parameter sets may change in the middle; kinds and rates do not.
        let infos = self.tracks.clone().unwrap_or_default();
        let sources: Vec<Source> = read
            .iter()
            .filter_map(|event| match event {
                FragmentEvent::Frame(frame) => source(&infos, &self.edits, frame),
                _ => None,
            })
            .collect();
        let skew = self.clock.skew(&sources);
        let mut placed = self.clock.place(&sources, ctx.msn, ctx.program_date_time).into_iter();
        if let Some(audio_late_ms) = skew {
            events.push(Event::Skew { audio_late_ms });
        }
        for event in read {
            match event {
                FragmentEvent::Tracks(tracks) => {
                    self.tracks = Some(tracks.clone());
                    events.push(Event::Tracks(tracks));
                }
                FragmentEvent::Frame(frame) => {
                    if source(&infos, &self.edits, &frame).is_none() {
                        continue;
                    }
                    let Some(at) = placed.next() else { continue };
                    if at.restarts {
                        events.push(Event::Discontinuity);
                    }
                    events.push(Event::Frame(MediaFrame {
                        track: frame.frame.track,
                        pts: at.pts,
                        dts: at.dts,
                        media_time: at.at,
                        wall: at.wall,
                        keyframe: frame.frame.keyframe,
                        data: frame.frame.data,
                    }));
                }
                FragmentEvent::Encrypted(_) => events.push(Event::Skipped { reason: Skip::Encrypted }),
                FragmentEvent::Skipped { track_id, reason } => {
                    events.push(Event::Skipped { reason: Skip::Fragment { track_id, reason } });
                }
                FragmentEvent::Truncated => events.push(Event::Truncated),
            }
        }
        in_time_order(events);
    }
}

/// The container orders frames by its own times; an edit list moves a track
/// against another. Frames between two other events are put in the order of the
/// clock, which keeps the order within a track.
fn in_time_order(events: &mut [Event]) {
    for run in events.split_mut(|e| !matches!(e, Event::Frame(_))) {
        run.sort_by_key(|e| match e {
            Event::Frame(frame) => frame.media_time,
            _ => Duration::ZERO,
        });
    }
}

/// What each track's edit list adds to its container times: the empty edit that
/// starts it late, less the media time it starts at (a picture's reordering
/// delay, an AAC encoder's priming). FFmpeg dates packets the same way, and it
/// is where its fMP4 writer puts the offset between sound and picture: `tfdt`
/// starts at 0 on both.
fn edits(init: &Init) -> Vec<(u32, i64)> {
    init.tracks
        .iter()
        .filter_map(|track| {
            let edit = track.edit?;
            let rate = track.track_info().ok()?.clock_rate;
            let empty = rescale(i128::from(edit.empty), init.timescale, rate);
            let skipped = rescale(i128::from(edit.media_time), track.timescale, rate);
            Some((track.id, empty.saturating_sub(skipped)))
        })
        .collect()
}

/// A frame's times for the clock.
fn source(infos: &[TrackInfo], edits: &[(u32, i64)], frame: &ReadFrame) -> Option<Source> {
    let index = usize::from(frame.frame.track);
    let info = infos.get(index)?;
    let edit = edits.iter().find(|&&(id, _)| id == frame.track_id).map_or(0, |&(_, ticks)| ticks);
    Some(Source {
        key: key_of(infos, index, info.kind),
        rate: info.clock_rate,
        dts: frame.dts.saturating_add(edit),
        pts: frame.frame.pts.saturating_add(edit),
    })
}

fn key_of(infos: &[TrackInfo], index: usize, kind: MediaKind) -> TrackKey {
    let rank = infos.iter().take(index).filter(|t| t.kind == kind).count();
    (kind, u8::try_from(rank).unwrap_or(u8::MAX))
}

/// Where the `moov` box of a self-contained segment ends, found among its
/// leading boxes (it precedes the first `moof`).
fn moov_end(data: &[u8]) -> Option<usize> {
    let mut pos = 0usize;
    while let Some((head, _)) = data.get(pos..)?.split_first_chunk::<8>() {
        let (size, kind) = head.split_at(4);
        let size = usize::try_from(u32::from_be_bytes(size.try_into().ok()?)).ok()?;
        if kind == b"moof" || kind == b"mdat" || size < 8 {
            return None;
        }
        pos = pos.checked_add(size).filter(|&end| end <= data.len())?;
        if kind == b"moov" {
            return Some(pos);
        }
    }
    None
}

#[cfg(test)]
#[path = "reader_tests.rs"]
mod tests;
