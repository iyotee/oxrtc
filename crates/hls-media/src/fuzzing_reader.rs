//! The harness of the `hls_segment` fuzz target (`fuzz/`) and of its property
//! tests: the input is a run of pushes into one [`SegmentReader`], each with a
//! context and bytes of its own choosing (raw ones, a valid segment cut and
//! mutated, or a segment with any `tfdt`), so that the clock carries from push
//! to push. Returns an error naming the invariant that broke; a panic is a
//! defect by itself.

use std::time::{Duration, SystemTime};

use bytes::Bytes;
use oxrtc_core::MediaKind;
use oxrtc_core::frame::validate_avcc;
use oxrtc_hls_playlist::KeyMethod;

use crate::build::{H264_PPS, H264_SPS, aac_track, avc_track, init};
use crate::build_frag::{KEY, Smp, Traf, fragment};
use crate::fuzzing_segment::templates;
use crate::{Event, Format, MAX_SAMPLE_BYTES, ResolvedKey, SegmentCtx, SegmentReader, sniff};

/// Pushes read from one input.
const MAX_STEPS: usize = 16;

/// The two maps a step may name: sound and picture, or a picture alone.
pub fn maps() -> [Bytes; 2] {
    [init(&[avc_track(1), aac_track(2)], 2, &[]).into(), init(&[avc_track(1)], 1, &[]).into()]
}

/// A segment of the first map with these decode times.
pub fn timed(video: u64, sound: u64) -> Vec<u8> {
    let picture: Vec<u8> = [&H264_SPS[..], &H264_PPS[..], &[0x65, 1, 2, 3][..]]
        .iter()
        .flat_map(|unit| [&u32::try_from(unit.len()).unwrap_or(0).to_be_bytes()[..], unit].concat())
        .collect();
    let frame = |data: &[u8]| Smp { duration: 3000, cts: 0, flags: KEY, data: data.to_vec() };
    let video = Traf::new(1, Some(video), vec![frame(&picture), frame(&picture)]);
    let sound = Traf::new(2, Some(sound), vec![frame(&[9; 24]), frame(&[8; 24])]);
    fragment(1, &[video, sound])
}

fn take<'a>(data: &mut &'a [u8], n: usize) -> &'a [u8] {
    let (head, rest) = data.split_at(n.min(data.len()));
    *data = rest;
    head
}

fn number(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |n, &b| (n << 8) | u64::from(b))
}

/// The bytes and the context of one step.
fn step(data: &mut &[u8], maps: &[Bytes; 2], segments: &[Vec<u8>]) -> (Bytes, SegmentCtx) {
    let head = take(data, 4);
    let byte = |i: usize| head.get(i).copied().unwrap_or(0);
    let (op, msn, len) = (byte(0), byte(1), usize::from(u16::from_be_bytes([byte(2), byte(3)])));
    let payload = take(data, len % 2048);
    let map = match (op >> 1) & 3 {
        0 => None,
        3 => Some(Bytes::copy_from_slice(payload)),
        n => maps.get(usize::from(n) - 1).cloned(),
    };
    let key = |method| ResolvedKey { method, key: [1; 16], iv: [2; 16] };
    let ctx = SegmentCtx {
        msn: u64::from(msn & 0x0F),
        part: (op & 0x10 != 0).then(|| u32::from(msn >> 4)),
        map,
        key: (op & 0x08 != 0).then(|| key(if msn & 0x80 != 0 { KeyMethod::Aes128 } else { KeyMethod::None })),
        discontinuity: op & 0x01 != 0,
        program_date_time: (op & 0x20 != 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_secs(u64::from(msn))),
        hint: (op & 0x40 != 0).then_some(Format::Ts),
    };
    let bytes = if op & 0x80 == 0 {
        payload.to_vec()
    } else if len & 1 == 0 {
        let (video, sound) = payload.split_at(payload.len().min(8));
        timed(number(video), number(sound.get(..8).unwrap_or(sound)))
    } else {
        let mut bytes = segments.get(usize::from(msn) % segments.len().max(1)).cloned().unwrap_or_default();
        for triple in payload.as_chunks::<3>().0 {
            let [a, b, xor] = *triple;
            let n = bytes.len().max(1);
            if let Some(slot) = bytes.get_mut(usize::from(u16::from_be_bytes([a, b])) % n) {
                *slot ^= xor;
            }
        }
        // A self-contained segment one time in four.
        match maps.first() {
            Some(map) if msn & 0x40 != 0 => [map.to_vec(), bytes].concat(),
            _ => bytes,
        }
    };
    (bytes.into(), ctx)
}

/// The last decode time of each track, by kind and rank.
type Last = Vec<((MediaKind, usize), i64)>;

fn check(reader: &SegmentReader, events: &[Event], last: &mut Last) -> Result<(), String> {
    for event in events {
        match event {
            Event::Tracks(tracks) => {
                for track in tracks {
                    track.validate().map_err(|e| format!("a track the core refuses: {e}"))?;
                }
            }
            Event::Frame(frame) => {
                let at = usize::from(frame.track);
                // The list may have changed after this frame, within the push.
                let Some(info) = reader.tracks().get(at) else { continue };
                if frame.pts < 0 || frame.dts < 0 {
                    return Err(format!("a negative time: {} {}", frame.pts, frame.dts));
                }
                if frame.data.is_empty() || frame.data.len() > MAX_SAMPLE_BYTES {
                    return Err(format!("a frame of {} bytes", frame.data.len()));
                }
                if info.kind == MediaKind::Video && validate_avcc(&frame.data).is_err() {
                    return Err("a picture that is not length-prefixed".to_owned());
                }
            }
            _ => {}
        }
    }
    // Times never go back on a track, while the track list stays.
    if events.iter().any(|e| matches!(e, Event::Tracks(_))) {
        last.clear();
        return Ok(());
    }
    for event in events {
        let Event::Frame(frame) = event else { continue };
        let at = usize::from(frame.track);
        let Some(info) = reader.tracks().get(at) else { continue };
        let rank = reader.tracks().iter().take(at).filter(|t| t.kind == info.kind).count();
        match last.iter_mut().find(|(key, _)| *key == (info.kind, rank)) {
            Some((_, time)) => {
                if frame.dts <= *time && frame.dts != i64::MAX {
                    return Err(format!("time went back: {} after {time}", frame.dts));
                }
                *time = frame.dts;
            }
            None => last.push(((info.kind, rank), frame.dts)),
        }
    }
    Ok(())
}

/// Runs the input as pushes into one reader; the frames it gave.
pub fn reader_pushes(mut data: &[u8]) -> Result<usize, String> {
    let _ = sniff(data);
    let maps = maps();
    let segments: Vec<Vec<u8>> = templates().into_iter().map(|(_, segment)| segment).collect();
    let mut reader = SegmentReader::new();
    let mut last = Last::new();
    let mut frames = 0;
    for _ in 0..MAX_STEPS {
        if data.is_empty() {
            break;
        }
        let (bytes, ctx) = step(&mut data, &maps, &segments);
        match reader.push(&bytes, &ctx) {
            Ok(events) => {
                let carried: usize =
                    events.iter().map(|e| if let Event::Frame(f) = e { f.data.len() } else { 0 }).sum();
                if carried > bytes.len().saturating_mul(4).saturating_add(64) {
                    return Err(format!("{carried} bytes out of {} in", bytes.len()));
                }
                frames += events.iter().filter(|e| matches!(e, Event::Frame(_))).count();
                frames += events.iter().filter(|e| matches!(e, Event::Frame(_))).count();
                check(&reader, &events, &mut last)?;
            }
            Err(e) => {
                if e.to_string().len() > 200 {
                    return Err(format!("an error of {} bytes", e.to_string().len()));
                }
            }
        }
    }
    Ok(frames)
}
