//! The harnesses of `fuzz/fuzz_targets/amf_values.rs` and `flv_tags.rs`, and
//! of their property tests (`fuzzing_tests.rs`, `fuzzing_flv_tests.rs`).

use std::time::Instant;

use bytes::Bytes;
use oxrtc_core::frame::validate_avcc;
use oxrtc_core::{Codec, MediaKind, TrackInfo};

use crate::amf::{AmfError, AmfValue, AmfWriteError, Limits, read_amf3_message, read_items, write_items};
use crate::{Demuxer, Event, Metadata, Refusal};

/// What an [`Event`] says, without the arrival time a frame carries: two
/// readings of the same bytes are compared by these.
#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// `Tracks`, or `TracksChanged` when the flag is set.
    Tracks(bool, Vec<TrackInfo>),
    /// A frame: track, pts, keyframe, data.
    Frame(u8, i64, bool, Bytes),
    /// `onMetaData`.
    Metadata(Metadata),
    /// A refused codec.
    Refused(Refusal),
    /// The end.
    End,
    /// What ended the stream early.
    Failed(crate::FlvError),
}

fn said(event: Event) -> Said {
    match event {
        Event::Tracks(tracks) => Said::Tracks(false, tracks),
        Event::TracksChanged(tracks) => Said::Tracks(true, tracks),
        Event::Frame(frame) => Said::Frame(frame.track, frame.pts, frame.keyframe, frame.data),
        Event::Metadata(metadata) => Said::Metadata(metadata),
        Event::Refused(refusal) => Said::Refused(refusal),
        Event::End => Said::End,
    }
}

/// The stream read in pieces of `piece` bytes, and the most bytes held of a
/// tag that had not wholly arrived.
pub fn read_in_pieces(data: &[u8], piece: usize, limits: &crate::Limits) -> (Vec<Said>, usize) {
    let mut demuxer = Demuxer::new(limits.clone());
    let now = Instant::now();
    let data = Bytes::copy_from_slice(data);
    let (mut events, mut held, mut at) = (Vec::new(), 0, 0);
    let mut failed = None;
    while at < data.len() && failed.is_none() {
        let end = data.len().min(at + piece.max(1));
        failed = demuxer.push(now, data.slice(at..end), &mut events).err();
        held = held.max(demuxer.buffered());
        at = end;
    }
    if failed.is_none() {
        failed = demuxer.finish(&mut events).err();
    }
    let mut all: Vec<Said> = events.into_iter().map(said).collect();
    all.extend(failed.map(Said::Failed));
    (all, held)
}

/// Any bytes through the FLV reader, cut into reads of a size the input
/// chooses: the same events as read whole, no more held than a tag, tracks
/// before any frame, no frame of a track that does not exist, video that
/// starts at a keyframe, H.26x frames with lengths that add up.
pub fn flv_bytes(data: &[u8]) -> Result<(), String> {
    let pick = |from_end: usize| {
        usize::from(data.len().checked_sub(from_end).and_then(|at| data.get(at)).copied().unwrap_or(0))
    };
    // The bytes that choose are the last ones, so that a file is a seed as it is.
    let usual = crate::Limits::default();
    let small = crate::Limits {
        max_tag_bytes: 8 + pick(2) * 8,
        max_probe_bytes: pick(3) * 4,
        max_probe_frames: pick(7) % 6,
        max_header_offset: 9 + (pick(4) % 32) as u32,
        max_unknown_tags: (pick(5) % 4) as u32,
        reorder_ms: (pick(6) * 16) as u32,
        ..crate::Limits::default()
    };
    for limits in [&usual, &small] {
        let (whole, _) = read_in_pieces(data, data.len(), limits);
        let (cut, held) = read_in_pieces(data, 1 + pick(1) % 64, limits);
        if whole != cut {
            return Err(format!("read differently in pieces: {} and {} events", whole.len(), cut.len()));
        }
        if held > limits.max_tag_bytes.max(crate::header::TAG_HEADER_LEN) {
            return Err(format!("{held} bytes held, over {}", limits.max_tag_bytes));
        }
        check_events(&whole, data.len())?;
    }
    Ok(())
}

fn check_events(events: &[Said], length: usize) -> Result<(), String> {
    let mut tracks: &[TrackInfo] = &[];
    // Whether each track has given a keyframe since its parameters were set.
    let mut started = [false; 2];
    let mut bytes = 0usize;
    for (at, event) in events.iter().enumerate() {
        match event {
            Said::Tracks(changed, now) => {
                if *changed == tracks.is_empty() {
                    return Err("the tracks were not announced once, then changed".to_owned());
                }
                let kinds = |kind| now.iter().filter(|t| t.kind == kind).count();
                if now.len() < tracks.len() || kinds(MediaKind::Video) > 1 || kinds(MediaKind::Audio) > 1 {
                    return Err(format!("tracks lost or repeated: {now:?}"));
                }
                for (index, (old, new)) in tracks.iter().zip(now).enumerate() {
                    if old.codec != new.codec {
                        return Err("a track changed codec".to_owned());
                    }
                    if old != new
                        && new.kind == MediaKind::Video
                        && let Some(flag) = started.get_mut(index)
                    {
                        *flag = false;
                    }
                }
                tracks = now;
            }
            Said::Frame(index, pts, keyframe, data) => {
                let Some(track) = tracks.get(usize::from(*index)) else {
                    return Err(format!("event {at}: a frame of track {index}, which is not announced"));
                };
                if *pts < 0 || data.is_empty() {
                    return Err(format!("event {at}: pts {pts}, {} bytes", data.len()));
                }
                bytes = bytes.saturating_add(data.len());
                if matches!(track.codec, Codec::H264 | Codec::H265) && validate_avcc(data).is_err() {
                    return Err(format!("event {at}: NAL lengths that do not add up"));
                }
                // Frames held during the probe were gated when they were read,
                // under the parameters announced or an earlier set.
                if let Some(flag) = started.get_mut(usize::from(*index)) {
                    if track.kind == MediaKind::Video && !*flag && !*keyframe && !events_changed_before(events, at) {
                        return Err(format!("event {at}: video that starts without a keyframe"));
                    }
                    *flag = true;
                }
            }
            _ => {}
        }
    }
    // A prefix of one byte widened to four makes a NAL of two bytes five.
    if bytes > length.saturating_mul(3) {
        return Err(format!("{bytes} bytes of frames out of {length} in"));
    }
    Ok(())
}

/// Whether the parameters changed while the frames were still held, in which
/// case the announced set is not the one the first frames were gated under.
fn events_changed_before(events: &[Said], at: usize) -> bool {
    events.get(..at).is_some_and(|before| before.iter().any(|e| matches!(e, Said::Tracks(true, _))))
}

/// Any bytes through the AMF readers: as AMF0, behind the switch to AMF3, and
/// as an AMF3 message, with the usual bounds and with small ones. What is
/// accepted stays within the bounds, and what AMF0 can say is written and
/// read back the same.
pub fn amf_bytes(data: &[u8]) -> Result<(), String> {
    let usual = Limits::default();
    // Small bounds chosen by the input, so that each of them is reached.
    let pick = |at: usize, most: usize| 1 + usize::from(data.get(at).copied().unwrap_or(0)) % most;
    let small = Limits {
        depth: pick(0, 5),
        members: pick(1, 6),
        string_bytes: pick(2, 24),
        long_string_bytes: pick(3, 24),
        values: pick(4, 40),
        references: pick(5, 5),
        expanded_bytes: pick(6, 64),
    };
    let switched = [&[0x11u8][..], data].concat();
    for limits in [&usual, &small] {
        check("AMF0", read_items(data, limits), data.len(), limits)?;
        check("AMF3", read_items(&switched, limits), switched.len(), limits)?;
        check("message", read_amf3_message(data, limits), data.len(), limits)?;
    }
    Ok(())
}

fn check(what: &str, read: Result<Vec<AmfValue>, AmfError>, length: usize, limits: &Limits) -> Result<(), String> {
    let values = match read {
        Ok(values) => values,
        Err(error) if error.offset <= length => return Ok(()),
        Err(error) => return Err(format!("{what}: an error past the end: {error}")),
    };
    let mut count = 0;
    for value in &values {
        bounded(value, 1, limits, &mut count).map_err(|broken| format!("{what}: {broken}"))?;
    }
    if count > limits.values {
        return Err(format!("{what}: {count} values, over {}", limits.values));
    }
    let written = match write_items(&values) {
        Ok(written) => written,
        // Types only AMF3 has, and a name that grew past 65,535 bytes when
        // what was not UTF-8 in it was replaced.
        Err(AmfWriteError::Amf3Only | AmfWriteError::NameTooLong) => return Ok(()),
        Err(error) => return Err(format!("{what}: not written: {error}")),
    };
    // References were repeated in full: the text is longer than what was
    // read, and every bound is lifted.
    let unbounded = Limits {
        depth: limits.depth,
        members: limits.members,
        string_bytes: usize::MAX,
        long_string_bytes: usize::MAX,
        values: usize::MAX,
        references: usize::MAX,
        expanded_bytes: usize::MAX,
    };
    let back = read_items(&written, &unbounded).map_err(|error| format!("{what}: not read back: {error}"))?;
    // Compared as bytes: a NaN is not equal to itself.
    match write_items(&back) {
        Ok(again) if again == written => Ok(()),
        _ => Err(format!("{what}: read back differently")),
    }
}

fn bounded(value: &AmfValue, depth: usize, limits: &Limits, count: &mut usize) -> Result<(), String> {
    *count += 1;
    if depth > limits.depth {
        return Err(format!("depth {depth}, over {}", limits.depth));
    }
    let mut children: Vec<&AmfValue> = Vec::new();
    let members = match value {
        AmfValue::Object(members) | AmfValue::EcmaArray(members) | AmfValue::TypedObject { members, .. } => {
            children.extend(members.iter().map(|(_, value)| value));
            members.len()
        }
        AmfValue::StrictArray(values) | AmfValue::VectorObject { values, .. } => {
            children.extend(values);
            values.len()
        }
        AmfValue::MixedArray { named, dense } => {
            children.extend(named.iter().map(|(_, value)| value));
            children.extend(dense);
            named.len() + dense.len()
        }
        AmfValue::Dictionary(pairs) => {
            children.extend(pairs.iter().flat_map(|(key, value)| [key, value]));
            pairs.len()
        }
        AmfValue::VectorInt(numbers) => {
            *count += numbers.len();
            numbers.len()
        }
        AmfValue::VectorUint(numbers) => {
            *count += numbers.len();
            numbers.len()
        }
        AmfValue::VectorDouble(numbers) => {
            *count += numbers.len();
            numbers.len()
        }
        _ => 0,
    };
    if members > limits.members {
        return Err(format!("{members} members, over {}", limits.members));
    }
    for child in children {
        bounded(child, depth + 1, limits, count)?;
    }
    Ok(())
}
