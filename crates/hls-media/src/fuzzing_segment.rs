//! The harness of the `cmaf_segment` fuzz target (`fuzz/`) and of its property
//! tests: any bytes as a segment read against an init segment, and valid
//! segments (every `tfhd` and `trun` shape the reader has) cut and mutated by
//! the input, read twice by one reader so that its state carries. Returns an
//! error naming the invariant that broke; a panic is a defect by itself.

use oxrtc_core::MediaKind;
use oxrtc_core::frame::validate_avcc;

use crate::build::{H264_PPS, H264_SPS, TrackSpec, aac_track, avc_track, avcc, init, sinf, trak, visual};
use crate::build_frag::{Base, DELTA, KEY, Offset, Smp, Traf, bx_fragment_wide, fragment};
use crate::{FragmentEvent, FragmentReader, Init, MAX_SAMPLE_BYTES, SegmentRead};

fn smp(duration: u32, cts: i32, flags: u32, data: Vec<u8>) -> Smp {
    Smp { duration, cts, flags, data }
}

fn au(units: &[&[u8]], prefix: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for unit in units {
        let length = u32::try_from(unit.len()).unwrap_or(0).to_be_bytes();
        out.extend(length.get(4usize.saturating_sub(prefix)..).unwrap_or_default());
        out.extend(*unit);
    }
    out
}

fn idr(prefix: usize) -> Vec<u8> {
    au(&[&H264_SPS, &H264_PPS, &[0x65, 1, 2, 3, 4, 5, 6, 7]], prefix)
}

fn delta(fill: u8, prefix: usize) -> Vec<u8> {
    au(&[&[0x41, fill, fill, fill, fill]], prefix)
}

fn video_init(fourcc: &[u8; 4], length_size: u8, in_band: bool, protected: bool) -> Init {
    let config = if in_band { avcc(length_size, &[], &[]) } else { avcc(length_size, &[&H264_SPS], &[&H264_PPS]) };
    let entry = if protected {
        visual(b"encv", 640, 360, &[config, sinf(b"avc1", b"cenc", None, None)].concat())
    } else {
        visual(fourcc, 640, 360, &config)
    };
    let spec =
        TrackSpec { id: 1, handler: b"vide", timescale: 90_000, language: 0x55C4, entry, edit: None, wide: false };
    Init::parse(&init(&[trak(&spec), aac_track(2)], 2, &[])).unwrap_or_default()
}

/// Valid inits with segments for them, of every shape the reader reads.
pub fn templates() -> Vec<(Init, Vec<u8>)> {
    let av = Init::parse(&init(&[avc_track(1), aac_track(2)], 2, &[])).unwrap_or_default();
    let mut out = Vec::new();
    // Pictures with reordering and sound, two fragments.
    let video = Traf::new(
        1,
        Some(900_000),
        vec![smp(3000, 6000, KEY, idr(4)), smp(3000, 3000, DELTA, delta(1, 4)), smp(3000, -3000, DELTA, delta(2, 4))],
    );
    let sound = Traf::new(2, Some(480_000), vec![smp(1024, 0, KEY, vec![9; 40]), smp(1024, 0, KEY, vec![8; 41])]);
    let mut first = fragment(1, &[video, sound]);
    first.extend(fragment(2, &[Traf::new(1, None, vec![smp(3000, 0, DELTA, delta(3, 4))])]));
    out.push((av.clone(), first));
    // Defaults in `tfhd`, no per-sample fields, a run with no data offset, 32-bit `tfdt`.
    let mut plain = Traf::new(1, Some(0), vec![smp(0, 0, 0, delta(1, 4)), smp(0, 0, 0, delta(2, 4))]);
    plain.fields = crate::build_frag::Fields { duration: false, size: false, flags: false, cts: false };
    plain.defaults = (Some(3600), Some(u32::try_from(delta(1, 4).len()).unwrap_or(0)), Some(DELTA));
    plain.first_flags = Some(KEY);
    plain.tfdt = Some((0, 5000));
    plain.version = 0;
    plain.base = Base::Data;
    plain.offset = Offset::None;
    out.push((av.clone(), fragment(1, &[plain])));
    // The legacy base rule, two tracks, a 64-bit `mdat`.
    let mut a = Traf::new(1, Some(0), vec![smp(3000, 0, KEY, idr(4))]);
    a.base = Base::Legacy;
    let mut b = Traf::new(2, Some(0), vec![smp(1024, 0, KEY, vec![5; 33])]);
    b.base = Base::Legacy;
    out.push((av, bx_fragment_wide(1, &[a, b])));
    // Two-byte lengths, parameter sets in band, no flags: the NAL types decide.
    let t = Traf::new(1, Some(0), vec![smp(3000, 0, 0, idr(2)), smp(3000, 0, 0, delta(4, 2))]);
    out.push((video_init(b"avc3", 2, true, false), fragment(1, &[t])));
    // An encrypted track with its auxiliary boxes.
    let mut t = Traf::new(1, Some(0), vec![smp(3000, 0, KEY, vec![1; 30]), smp(3000, 0, DELTA, vec![2; 20])]);
    t.extra = vec![crate::build::full(b"senc", 0, &[0, 0, 0, 0]), crate::build::bx(b"saio", &[0; 8])];
    out.push((video_init(b"avc1", 4, false, true), fragment(1, &[t])));
    out
}

fn check(reader: &FragmentReader, data: &[u8], read: &SegmentRead) -> Result<(), String> {
    let tracks = reader.tracks();
    // What is handed back is bounded by what was given (the rewrite to
    // four-byte prefixes can at most double a sample of one-byte NALs).
    let mut bytes = 0usize;
    let mut last_truncated = false;
    for (n, event) in read.events.iter().enumerate() {
        last_truncated = matches!(event, FragmentEvent::Truncated);
        if last_truncated && n + 1 != read.events.len() {
            return Err("Truncated is not the last event".into());
        }
        match event {
            FragmentEvent::Frame(frame) => {
                let info =
                    tracks.get(usize::from(frame.frame.track)).ok_or("a frame of a track that does not exist")?;
                if frame.frame.data.is_empty() || frame.frame.data.len() > MAX_SAMPLE_BYTES.saturating_mul(4) {
                    return Err("a frame outside its bounds".into());
                }
                if info.kind == MediaKind::Video {
                    validate_avcc(&frame.frame.data).map_err(|e| format!("a video frame that is not AVCC: {e}"))?;
                }
                bytes = bytes.saturating_add(frame.frame.data.len());
            }
            FragmentEvent::Tracks(list) => {
                for info in list {
                    info.validate().map_err(|e| format!("a track the core refuses: {e}"))?;
                }
            }
            FragmentEvent::Encrypted(run) => {
                bytes = bytes.saturating_add(run.samples.iter().map(|s| s.data.len()).sum::<usize>());
            }
            FragmentEvent::Skipped { .. } | FragmentEvent::Truncated => {}
        }
    }
    let _ = last_truncated;
    if bytes > data.len().saturating_mul(4).saturating_add(64) {
        return Err(format!("{bytes} bytes out of {} in", data.len()));
    }
    Ok(())
}

fn read_twice(init: &Init, data: &[u8]) -> Result<(), String> {
    let mut reader = FragmentReader::new(init);
    let bytes = bytes::Bytes::copy_from_slice(data);
    for _ in 0..2 {
        match reader.read(&bytes) {
            Ok(read) => check(&reader, data, &read)?,
            Err(_) if data.len() > crate::MAX_SEGMENT_BYTES => {}
            Err(e) => return Err(format!("refused a segment of {} bytes: {e}", data.len())),
        }
    }
    Ok(())
}

/// Any bytes as a segment of each template's init, then a template's segment
/// cut and mutated by them.
pub fn segment_bytes(data: &[u8]) -> Result<(), String> {
    let all = templates();
    for (init, _) in all.iter().take(2) {
        read_twice(init, data)?;
    }
    let (Some(&choice), Some(&cut), rest) = (data.first(), data.get(1), data.get(2..).unwrap_or_default()) else {
        return Ok(());
    };
    let Some((init, template)) = all.get(usize::from(choice) % all.len().max(1)) else { return Ok(()) };
    let mut bytes = template.clone();
    for triple in rest.as_chunks::<3>().0.iter() {
        let at = usize::from(u16::from_be_bytes([
            triple.first().copied().unwrap_or(0),
            triple.get(1).copied().unwrap_or(0),
        ]));
        let len = bytes.len().max(1);
        if let Some(byte) = bytes.get_mut(at % len) {
            *byte ^= triple.get(2).copied().unwrap_or(0);
        }
    }
    let keep = bytes.len() * usize::from(cut) / 255;
    bytes.truncate(keep);
    read_twice(init, &bytes)
}
