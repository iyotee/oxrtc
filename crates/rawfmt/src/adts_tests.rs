use oxrtc_core::{Codec, CodecParams};

use super::*;
use crate::reader::ReaderOptions;
use crate::samples;

fn run(chunk: usize, bytes: &[u8]) -> (Vec<Unit>, Result<(), RawError>) {
    let mut reader = AdtsReader::default();
    let mut out = Vec::new();
    for piece in bytes.chunks(chunk.max(1)) {
        if let Err(e) = reader.push(piece, &mut out) {
            return (out, Err(e));
        }
        assert!(reader.held() <= MAX_HELD, "held {}", reader.held());
    }
    reader.finish(&mut out);
    (out, Ok(()))
}

fn frames(units: &[Unit]) -> Vec<&Frame> {
    units.iter().filter_map(|u| if let Unit::Frame(f) = u { Some(f) } else { None }).collect()
}

/// A frame of `payload` bytes with the header fields given.
fn frame(sfi: u8, channels: u8, profile: u8, blocks: u8, protection_absent: bool, payload: usize) -> Vec<u8> {
    let header = if protection_absent { 7 } else { 9 };
    let len = header + payload;
    let mut out = vec![
        0xff,
        0xf0 | 0x08 | u8::from(protection_absent),
        (profile << 6) | (sfi << 2) | (channels >> 2),
        ((channels & 3) << 6) | ((len >> 11) & 3) as u8,
        ((len >> 3) & 0xff) as u8,
        (((len & 7) << 5) | 0x1f) as u8,
        0xfc | blocks,
    ];
    out.resize(len, 0x21);
    out
}

#[test]
fn frames_are_the_payloads_dated_by_samples() {
    let bytes = samples::adts(6);
    let (units, result) = run(bytes.len(), &bytes);
    result.unwrap();
    let Unit::Tracks(tracks) = &units[0] else { panic!("{units:?}") };
    assert_eq!((tracks[0].codec, tracks[0].clock_rate, tracks[0].channels), (Codec::Aac, 44_100, 2));
    // AAC-LC (2), index 4, 2 channels: 0x12 0x10.
    assert_eq!(tracks[0].params, CodecParams::Aac { config: Bytes::from_static(&[0x12, 0x10]) });
    let got = frames(&units);
    assert_eq!(got.len(), 6);
    for (i, f) in got.iter().enumerate() {
        assert_eq!(f.pts, 1024 * i as i64);
        assert_eq!(f.data.len(), 33 + i * 3);
        assert!(f.keyframe);
    }
}

#[test]
fn every_chunking_gives_the_same_frames() {
    let bytes = samples::adts(12);
    let (whole, _) = run(bytes.len(), &bytes);
    let reference: Vec<_> = frames(&whole).iter().map(|f| (f.pts, f.data.clone())).collect();
    assert_eq!(reference.len(), 12);
    for chunk in [1, 2, 3, 7, 40, 100, 1000] {
        let (units, result) = run(chunk, &bytes);
        result.unwrap();
        let got: Vec<_> = frames(&units).iter().map(|f| (f.pts, f.data.clone())).collect();
        assert_eq!(got, reference, "chunk {chunk}");
    }
}

#[test]
fn garbage_between_frames_is_skipped_and_counted() {
    let mut bytes = samples::adts(7);
    let at: usize = (0..4).map(|i| samples::adts_frame(40 + i * 3).len()).sum();
    let junk: Vec<u8> = (0..500u32).map(|i| if i % 7 == 0 { 0xff } else { 0x13 }).collect();
    bytes.splice(at..at, junk);
    let (units, result) = run(1000, &bytes);
    result.unwrap();
    // The frame before the garbage has no header after it to confirm it: it
    // is thrown away with the garbage, the other six are read.
    let got = frames(&units);
    assert_eq!(got.len(), 6);
    assert_eq!(got.iter().map(|f| f.pts).collect::<Vec<_>>(), vec![0, 1024, 2048, 3072, 4096, 5120]);
    let skipped: usize = units
        .iter()
        .filter_map(|u| if let Unit::Note(Note::Resync { skipped }) = u { Some(*skipped) } else { None })
        .sum();
    assert_eq!(skipped, 500 + 40 + 9);
}

#[test]
fn junk_in_front_is_skipped() {
    let mut bytes = b"ID3\x04\0\0\0\0\0\0junk".to_vec();
    bytes.extend(samples::adts(5));
    let (units, result) = run(13, &bytes);
    result.unwrap();
    assert_eq!(frames(&units).len(), 5);
    assert!(matches!(
        units.iter().find(|u| matches!(u, Unit::Note(_))),
        Some(Unit::Note(Note::Resync { skipped: 14 }))
    ));
}

#[test]
fn a_header_that_nothing_confirms_is_not_a_frame() {
    // One real-looking header followed by text: three in a row are needed at the start.
    let mut bytes = samples::adts_frame(60);
    bytes.extend(b"not an adts stream, but long enough to decide");
    bytes.extend(samples::adts(4));
    let (units, result) = run(5, &bytes);
    result.unwrap();
    assert_eq!(frames(&units).len(), 4);
}

#[test]
fn a_stream_with_no_frame_in_64_kib_is_refused() {
    let bytes = vec![0x13u8; 70_000];
    let (_, result) = run(4096, &bytes);
    let RawError::Protocol(why) = result.unwrap_err() else { panic!() };
    assert!(why.contains("64 KiB"));
}

#[test]
fn the_last_frame_of_a_file_has_no_header_after_it_and_is_read() {
    for n in [1usize, 2, 3] {
        let bytes = samples::adts(n);
        let (units, result) = run(64, &bytes);
        result.unwrap();
        assert_eq!(frames(&units).len(), n, "{n} frames");
    }
    // A cut last frame is not published.
    let mut bytes = samples::adts(4);
    bytes.truncate(bytes.len() - 5);
    let (units, _) = run(64, &bytes);
    assert_eq!(frames(&units).len(), 3);
}

#[test]
fn a_crc_is_skipped_and_the_rate_sets_the_clock() {
    let mut bytes = Vec::new();
    for _ in 0..4 {
        bytes.extend(frame(8, 1, 1, 0, false, 30)); // 16 kHz mono, CRC present
    }
    let (units, result) = run(bytes.len(), &bytes);
    result.unwrap();
    let Unit::Tracks(tracks) = &units[0] else { panic!() };
    assert_eq!((tracks[0].clock_rate, tracks[0].channels), (16_000, 1));
    let got = frames(&units);
    assert_eq!(got.len(), 4);
    assert!(got.iter().all(|f| f.data.len() == 30 && f.data.iter().all(|b| *b == 0x21 || *b == 0xfc)));
    assert_eq!(got[3].pts, 3 * 1024);
}

#[test]
fn several_blocks_and_program_config_layouts_are_refused_with_a_reason() {
    let multi: Vec<u8> = (0..4).flat_map(|_| frame(4, 2, 1, 1, true, 30)).collect();
    let (_, result) = run(100, &multi);
    let RawError::Unsupported(why) = result.unwrap_err() else { panic!() };
    assert!(why.contains("raw data blocks"));
    let pce: Vec<u8> = (0..4).flat_map(|_| frame(4, 0, 1, 0, true, 30)).collect();
    let (_, result) = run(100, &pce);
    let RawError::Unsupported(why) = result.unwrap_err() else { panic!() };
    assert!(why.contains("program config"));
}

#[test]
fn six_and_eight_channel_layouts_have_their_counts() {
    for (layout, count) in [(6u8, 6u16), (7, 8)] {
        let bytes: Vec<u8> = (0..4).flat_map(|_| frame(3, layout, 1, 0, true, 20)).collect();
        let (units, result) = run(bytes.len(), &bytes);
        result.unwrap();
        let Unit::Tracks(tracks) = &units[0] else { panic!() };
        assert_eq!(tracks[0].channels, count);
        tracks[0].validate().unwrap();
    }
}

#[test]
fn a_change_of_rate_announces_the_track_again() {
    let mut bytes: Vec<u8> = (0..4).flat_map(|_| frame(4, 2, 1, 0, true, 30)).collect();
    bytes.extend((0..4).flat_map(|_| frame(3, 2, 1, 0, true, 30)));
    let (units, result) = run(97, &bytes);
    result.unwrap();
    let tracks: Vec<_> =
        units.iter().filter_map(|u| if let Unit::Tracks(t) = u { Some(t[0].clock_rate) } else { None }).collect();
    assert_eq!(tracks, vec![44_100, 48_000]);
    assert!(units.iter().any(|u| matches!(u, Unit::Discontinuity)));
    let got = frames(&units);
    // The last frame before the change has no header of its stream after it
    // to confirm it: it is the one a change costs.
    assert_eq!(got.len(), 7);
    assert_eq!(got[3].pts, 0);
}

#[test]
fn the_registry_builds_it_and_the_reader_is_paced_and_stream_dated() {
    let reader = crate::registry::Registry::builtin().build(&Format::Adts, &ReaderOptions::default()).unwrap();
    assert!(reader.paced());
    assert_eq!(reader.dating(), Dating::Stream);
    assert!(crate::registry::Registry::builtin().build(&Format::H264, &ReaderOptions::default()).is_ok());
}
