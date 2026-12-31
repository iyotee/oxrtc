//! The reader of media fragments: the segments (or parts) of a CMAF/fMP4
//! stream read, against the init segment they follow, into the core's frames.
//!
//! A segment is `styp`?, `sidx`?, then `moof` and `mdat` pairs, possibly
//! several (an LL-HLS segment given as the concatenation of its parts). What a
//! reader hands back, in decode order:
//!
//! - a [`Frame`] per sample, its time on the core's clock for the track
//!   (90 kHz for a picture, the sample rate for a sound), its keyframe flag
//!   from the sample flags (from the NAL types for `avc3`/`hev1` and where the
//!   flags say nothing), its H.264/H.265 bytes in the core's four-byte length
//!   prefixes;
//! - a [`FragmentEvent::Tracks`] before the first frame of new in-band
//!   parameter sets;
//! - a [`FragmentEvent::Truncated`] after the whole samples of a segment cut
//!   by a stall, never a corrupt frame;
//! - a [`FragmentEvent::Skipped`] for what it did not read and why.

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use crate::fragment_state::{Slot, updated_params};
use crate::moof::{Aux, Known, Sample, TrafError, parse_moof};
use crate::rescale::rescale;
use crate::sample::{audio_key, flags_say_key, scan, to_four_byte_prefixes};
use crate::{Init, segment};

/// Largest segment read: a 20 Mbit/s stream's 6 s segment is 15 MB.
pub const MAX_SEGMENT_BYTES: usize = 64 * 1024 * 1024;
/// Largest sample read (the core's image bound).
pub const MAX_SAMPLE_BYTES: usize = 16 * 1024 * 1024;
/// Most `moof` boxes read from one segment.
pub const MAX_FRAGMENTS: usize = 1 << 16;
pub use crate::moof::MAX_FRAGMENT_SAMPLES;

/// Why a segment was not read at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SegmentError {
    /// Over [`MAX_SEGMENT_BYTES`].
    #[error("segment of {len} bytes, over {max}")]
    TooLarge {
        /// Its length.
        len: usize,
        /// The bound.
        max: usize,
    },
}

/// What was not read, and why. Reasons name the rule, never the bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// A `traf` of a track the init segment does not have.
    UnknownTrack,
    /// A track whose codec oxrtc does not carry.
    Unsupported,
    /// A fragment, or the walk of the segment, that does not read.
    BadFragment(&'static str),
    /// A sample that cannot be a frame.
    BadSample(&'static str),
}

/// A frame and the times it came with.
#[derive(Debug, Clone)]
pub struct ReadFrame {
    /// The frame: its `track` indexes [`FragmentReader::tracks`], its `pts` is
    /// on that track's clock.
    pub frame: Frame,
    /// Decode time on the same clock (equal to `pts` without B-frames).
    pub dts: i64,
    /// Decode time in the track's own timescale, as `tfdt` and the durations
    /// said (what the media clock of HSFM3 unwraps and compares).
    pub ticks: u64,
    /// The track id of the init segment.
    pub track_id: u32,
}

/// One sample of an encrypted track: not readable until decrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedSample {
    /// Decode time in the track's timescale.
    pub dts: u64,
    /// Composition offset in the track's timescale.
    pub cts: i64,
    /// Duration in the track's timescale.
    pub duration: u32,
    /// The ISO sample flags.
    pub flags: u32,
    /// The bytes as received (ciphertext).
    pub data: Bytes,
}

/// The samples of one `traf` of an encrypted track, with the boxes that say
/// how to decrypt them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedRun {
    /// The track id of the init segment.
    pub track_id: u32,
    /// Its samples.
    pub samples: Vec<EncryptedSample>,
    /// `senc`, `saiz` and `saio`.
    pub aux: Aux,
}

/// What reading a segment gave, in order.
#[derive(Debug, Clone)]
pub enum FragmentEvent {
    /// The track list changed (in-band parameter sets): every carried track,
    /// the new one with its parameters. Precedes the frame that carries them.
    Tracks(Vec<TrackInfo>),
    /// A frame.
    Frame(ReadFrame),
    /// Samples of an encrypted track, for the decryption layer.
    Encrypted(EncryptedRun),
    /// Something not read.
    Skipped {
        /// The track id, 0 when the fragment named none.
        track_id: u32,
        /// Why.
        reason: SkipReason,
    },
    /// The segment ended inside a sample or a box: what precedes was read.
    Truncated,
}

/// Counts for one segment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadStats {
    /// `moof` boxes read.
    pub fragments: u32,
    /// Frames published.
    pub frames: u32,
    /// Things skipped.
    pub skipped: u32,
    /// `emsg` boxes met and skipped.
    pub emsg: u32,
    /// New parameter sets the core refused.
    pub refused_params: u32,
}

/// What [`FragmentReader::read`] gives.
#[derive(Debug, Clone, Default)]
pub struct SegmentRead {
    /// Events, in order.
    pub events: Vec<FragmentEvent>,
    /// Counts.
    pub stats: ReadStats,
}

/// Reads the segments that follow one init segment. It keeps, from segment to
/// segment, each track's decode time (a `traf` with no `tfdt` continues it) and
/// its current parameter sets.
#[derive(Debug, Clone)]
pub struct FragmentReader {
    slots: Vec<Slot>,
    infos: Vec<TrackInfo>,
}

impl FragmentReader {
    /// A reader for the segments of `init`. A track oxrtc does not carry has no
    /// index in [`FragmentReader::tracks`] and its samples are skipped.
    pub fn new(init: &Init) -> Self {
        let mut infos = Vec::new();
        let slots = init.tracks.iter().map(|track| Slot::new(init, track, &mut infos)).collect();
        Self { slots, infos }
    }

    /// The tracks carried, in the order of [`Frame::track`].
    pub fn tracks(&self) -> &[TrackInfo] {
        &self.infos
    }

    /// Reads one segment (or part, or the concatenation of parts).
    pub fn read(&mut self, data: &Bytes) -> Result<SegmentRead, SegmentError> {
        if data.len() > MAX_SEGMENT_BYTES {
            return Err(SegmentError::TooLarge { len: data.len(), max: MAX_SEGMENT_BYTES });
        }
        let layout = segment::layout(data);
        let mut out = SegmentRead::default();
        out.stats.emsg = layout.emsg;
        let mut past_the_end = false;
        // A sample's bytes are read once: samples that overlap would turn a
        // small segment into a large output, so what is emitted never exceeds
        // the data of the `mdat` boxes.
        let mut bytes_left: usize =
            layout.mdats.iter().map(|&(from, to)| usize::try_from(to - from).unwrap_or(0)).sum();
        for &(start, body) in &layout.moofs {
            out.stats.fragments += 1;
            let known: Vec<Known> = self.slots.iter().map(Slot::known).collect();
            let mut picked: Vec<(usize, Sample)> = Vec::new();
            for traf in parse_moof(body, start as u64, &known) {
                let traf = match traf {
                    Ok(traf) => traf,
                    Err(TrafError::Unknown(id)) => {
                        skip(&mut out, id, SkipReason::UnknownTrack);
                        continue;
                    }
                    Err(TrafError::Bad(why)) => {
                        skip(&mut out, 0, SkipReason::BadFragment(why));
                        continue;
                    }
                };
                let Some(at) = self.slots.iter().position(|s| s.id == traf.track_id) else { continue };
                let Some(slot) = self.slots.get_mut(at) else { continue };
                slot.next_dts = traf.next_dts;
                let mut placed = Vec::with_capacity(traf.samples.len());
                for sample in &traf.samples {
                    match place(sample, &layout.mdats, data.len(), &mut bytes_left) {
                        Place::Inside => placed.push(*sample),
                        Place::Past => {
                            past_the_end = true;
                            break;
                        }
                        Place::Outside(why) => {
                            skip(&mut out, traf.track_id, SkipReason::BadFragment(why));
                            break;
                        }
                    }
                }
                if !slot.carried() {
                    skip(&mut out, traf.track_id, SkipReason::Unsupported);
                } else if slot.protected {
                    let samples = placed.iter().filter_map(|s| encrypted(s, data)).collect();
                    out.events.push(FragmentEvent::Encrypted(EncryptedRun {
                        track_id: traf.track_id,
                        samples,
                        aux: traf.aux,
                    }));
                } else {
                    picked.extend(placed.into_iter().map(|s| (at, s)));
                }
            }
            // Decode order across the tracks of one `moof`, stable inside a track.
            picked.sort_by_key(|(at, s)| {
                let scale = self.slots.get(*at).map_or(1, |slot| slot.timescale.max(1));
                (u128::from(s.dts) * 1_000_000_000) / u128::from(scale)
            });
            for (at, sample) in picked {
                self.sample(at, &sample, data, &mut out);
            }
            if past_the_end {
                break;
            }
        }
        if layout.bad {
            skip(&mut out, 0, SkipReason::BadFragment("a box with an impossible size"));
        }
        if layout.too_many {
            skip(&mut out, 0, SkipReason::BadFragment("more fragments than a segment may hold"));
        }
        if past_the_end || layout.cut {
            out.events.push(FragmentEvent::Truncated);
        }
        Ok(out)
    }

    /// One sample into an event (or the reason it is not).
    fn sample(&mut self, at: usize, s: &Sample, data: &Bytes, out: &mut SegmentRead) {
        let Some(slot) = self.slots.get(at) else { return };
        let (track_id, scale, clock, length_size, in_band) =
            (slot.id, slot.timescale, slot.clock, slot.length_size, slot.in_band);
        let (Some(index), Some(codec)) = (slot.index, slot.codec) else { return };
        let bad = |out: &mut SegmentRead, why| skip(out, track_id, SkipReason::BadSample(why));
        let size = usize::try_from(s.size).unwrap_or(usize::MAX);
        if size == 0 {
            return bad(out, "an empty sample");
        }
        if size > MAX_SAMPLE_BYTES {
            return bad(out, "a sample over 16 MiB");
        }
        let start = usize::try_from(s.offset).unwrap_or(usize::MAX);
        let Some(raw) = start.checked_add(size).and_then(|end| data.get(start..end).map(|_| data.slice(start..end)))
        else {
            return bad(out, "a sample outside the segment");
        };
        let (bytes, key, found) = if is_video(codec) {
            let bytes = match to_four_byte_prefixes(&raw, length_size) {
                Ok(bytes) => bytes,
                Err(why) => return bad(out, why),
            };
            let found = scan(&bytes, codec);
            let key = match (in_band, flags_say_key(s.flags)) {
                (false, Some(by_flags)) => by_flags,
                _ => found.key,
            };
            (bytes, key, Some(found))
        } else {
            (raw, audio_key(s.flags), None)
        };
        let dts = rescale(i128::from(s.dts), scale, clock);
        let pts = rescale(i128::from(s.dts) + i128::from(s.cts), scale, clock);
        if let Some(found) = found
            && let Some(current) = self.infos.get(usize::from(index)).map(|info| info.params.clone())
            && let Some(update) = updated_params(codec, &current, &found)
        {
            match self.change_params(index, update) {
                Some(tracks) => out.events.push(FragmentEvent::Tracks(tracks)),
                None => out.stats.refused_params += 1,
            }
        }
        out.stats.frames += 1;
        let frame = Frame::new(index, pts, key, bytes).decoded_at(dts);
        out.events.push(FragmentEvent::Frame(ReadFrame { frame, dts, ticks: s.dts, track_id }));
    }

    /// Gives track `index` new parameters if the core accepts them; the track
    /// list then, or `None` when it refuses them and the old ones stay.
    fn change_params(&mut self, index: u8, params: CodecParams) -> Option<Vec<TrackInfo>> {
        let current = self.infos.get(usize::from(index))?.clone();
        let next = current.with_params(params);
        next.validate().ok()?;
        *self.infos.get_mut(usize::from(index))? = next;
        Some(self.infos.clone())
    }
}

fn skip(out: &mut SegmentRead, track_id: u32, reason: SkipReason) {
    out.stats.skipped += 1;
    out.events.push(FragmentEvent::Skipped { track_id, reason });
}

fn encrypted(s: &Sample, data: &Bytes) -> Option<EncryptedSample> {
    let start = usize::try_from(s.offset).ok()?;
    let end = start.checked_add(usize::try_from(s.size).ok()?)?;
    Some(EncryptedSample {
        dts: s.dts,
        cts: s.cts,
        duration: s.duration,
        flags: s.flags,
        data: data.get(start..end).map(|_| data.slice(start..end))?,
    })
}

/// Where a sample's bytes are.
enum Place {
    /// In an `mdat` that arrived.
    Inside,
    /// Past the end of what arrived: the segment was cut.
    Past,
    /// Elsewhere: the fragment lies.
    Outside(&'static str),
}

fn place(s: &Sample, mdats: &[(u64, u64)], len: usize, bytes_left: &mut usize) -> Place {
    let Some(end) = s.offset.checked_add(u64::from(s.size)) else {
        return Place::Outside("a sample offset over 64 bits");
    };
    if end > len as u64 {
        return Place::Past;
    }
    if !mdats.iter().any(|&(from, to)| from <= s.offset && end <= to) {
        return Place::Outside("a sample outside the mdat");
    }
    let size = usize::try_from(s.size).unwrap_or(usize::MAX);
    match bytes_left.checked_sub(size) {
        Some(left) => {
            *bytes_left = left;
            Place::Inside
        }
        None => Place::Outside("samples that overlap"),
    }
}

fn is_video(codec: Codec) -> bool {
    matches!(codec, Codec::H264 | Codec::H265)
}
