use oxrtc_core::frame::validate_avcc;

use super::*;
use crate::registry::Registry;

fn hex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

/// x264's parameter sets for 320x240 at 25 pictures a second (VUI timing).
const SPS: &str = "6764000dacb20283f60220000003002000000641e28549";
const PPS: &str = "68ebc3cb22c0";
const VPS265: &str = "40010c01ffff01600000030090000003000003003c959809";
const SPS265: &str = "42010101600000030090000003000003003ca00a080f165959a4932bc05a02000007d20000ea6010";
const PPS265: &str = "4401c172b46240";

fn code(nal: &[u8], four: bool) -> Vec<u8> {
    let mut out = if four { vec![0, 0, 0, 1] } else { vec![0, 0, 1] };
    out.extend(nal);
    out
}

/// A slice of H.264 whose payload carries no zero pair (no emulation prevention).
fn slice(idr: bool, first: bool, n: u8) -> Vec<u8> {
    vec![if idr { 0x65 } else { 0x41 }, if first { 0x88 } else { 0x44 }, n | 1, 0x55, 0x66, 0x77]
}

/// `gops` groups of an IDR and `p` P pictures, with parameter sets before each IDR.
fn h264_stream(gops: u8, p: u8) -> Vec<u8> {
    let mut out = Vec::new();
    for g in 0..gops {
        out.extend(code(&hex(SPS), true));
        out.extend(code(&hex(PPS), true));
        out.extend(code(&slice(true, true, g), g % 2 == 0));
        for n in 0..p {
            out.extend(code(&slice(false, true, n), true));
        }
    }
    out
}

fn reader(codec: Codec, options: &ReaderOptions) -> Bitstream {
    Bitstream::new(codec, options).unwrap()
}

fn read(codec: Codec, bytes: &[u8], step: usize, options: &ReaderOptions) -> (Vec<Unit>, usize) {
    let mut reader = reader(codec, options);
    let mut out = Vec::new();
    let mut peak = 0;
    for piece in bytes.chunks(step) {
        reader.push(piece, &mut out).unwrap();
        peak = peak.max(reader.held());
    }
    reader.finish(&mut out);
    (out, peak)
}

fn frames(units: &[Unit]) -> Vec<(i64, bool, Vec<u8>)> {
    units
        .iter()
        .filter_map(|unit| match unit {
            Unit::Frame(frame) => Some((frame.pts, frame.keyframe, frame.data.to_vec())),
            _ => None,
        })
        .collect()
}

fn tracks(units: &[Unit]) -> Vec<&TrackInfo> {
    units.iter().filter_map(|unit| if let Unit::Tracks(list) = unit { list.first() } else { None }).collect()
}

fn notes(units: &[Unit]) -> Vec<Note> {
    units.iter().filter_map(|unit| if let Unit::Note(note) = unit { Some(*note) } else { None }).collect()
}

#[test]
fn every_picture_comes_out_once_whatever_the_cut() {
    let bytes = h264_stream(3, 4);
    let (whole, _) = read(Codec::H264, &bytes, bytes.len(), &ReaderOptions::default());
    let reference = frames(&whole);
    assert_eq!(reference.len(), 15);
    for step in [1, 2, 3, 5, 7, 64, 1000] {
        let (cut, peak) = read(Codec::H264, &bytes, step, &ReaderOptions::default());
        assert_eq!(
            frames(&cut).iter().map(|f| (f.1, f.2.clone())).collect::<Vec<_>>(),
            reference.iter().map(|f| (f.1, f.2.clone())).collect::<Vec<_>>(),
            "step {step}"
        );
        assert!(peak < 400, "held {peak} at step {step}");
    }
    for (_, key, data) in &reference {
        assert!(validate_avcc(data).is_ok());
        assert_eq!(*key, nal_of(data, 5));
    }
}

fn nal_of(data: &[u8], kind: u8) -> bool {
    oxrtc_core::frame::NalUnits::new(data).any(|n| n[0] & 0x1f == kind)
}

#[test]
fn the_track_is_announced_once_with_the_stream_own_parameter_sets() {
    let bytes = h264_stream(3, 2);
    let (units, _) = read(Codec::H264, &bytes, 100, &ReaderOptions::default());
    let list = tracks(&units);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].codec, Codec::H264);
    assert_eq!(list[0].clock_rate, 90_000);
    assert_eq!(list[0].params, CodecParams::H264 { sps: Bytes::from(hex(SPS)), pps: Bytes::from(hex(PPS)) });
    // The tracks come before the first frame.
    assert!(matches!(units.first(), Some(Unit::Tracks(_))));
}

#[test]
fn a_stream_joined_mid_way_starts_at_its_next_keyframe() {
    let mut bytes = Vec::new();
    for n in 0..5 {
        bytes.extend(code(&slice(false, true, n), true));
    }
    bytes.extend(h264_stream(1, 2));
    let (units, _) = read(Codec::H264, &bytes, 9, &ReaderOptions::default());
    let got = frames(&units);
    assert_eq!(got.len(), 3);
    assert!(got[0].1);
    assert_eq!(got[0].0, 0);
    let skipped: usize =
        notes(&units).iter().map(|n| if let Note::Resync { skipped } = n { *skipped } else { 0 }).sum();
    assert_eq!(skipped, 5 * 10);
}

#[test]
fn a_keyframe_without_parameter_sets_is_not_started_on() {
    let mut bytes = Vec::new();
    bytes.extend(code(&slice(true, true, 1), true));
    bytes.extend(code(&slice(false, true, 2), true));
    let (units, _) = read(Codec::H264, &bytes, 7, &ReaderOptions::default());
    assert!(frames(&units).is_empty());
    assert!(tracks(&units).is_empty());
}

#[test]
fn the_vui_rate_dates_the_pictures_exactly_and_the_reader_asks_to_be_paced() {
    let bytes = h264_stream(1, 9);
    let mut reader = reader(Codec::H264, &ReaderOptions::default());
    assert_eq!(reader.dating(), Dating::Arrival);
    assert!(!reader.paced());
    let mut out = Vec::new();
    reader.push(&bytes, &mut out).unwrap();
    reader.finish(&mut out);
    assert_eq!(reader.dating(), Dating::Stream);
    assert!(reader.paced());
    let times: Vec<i64> = frames(&out).iter().map(|f| f.0).collect();
    assert_eq!(times, (0..10).map(|n| n * 3600).collect::<Vec<_>>());
}

#[test]
fn fps_in_the_options_wins_over_the_vui() {
    let options = ReaderOptions { fps: Some((10, 1)), ..ReaderOptions::default() };
    let (units, _) = read(Codec::H264, &h264_stream(1, 3), 50, &options);
    let times: Vec<i64> = frames(&units).iter().map(|f| f.0).collect();
    assert_eq!(times, [0, 9000, 18000, 27000]);
    let bad = ReaderOptions { fps: Some((0, 1)), ..ReaderOptions::default() };
    assert!(matches!(Bitstream::new(Codec::H264, &bad), Err(RawError::Protocol(_))));
    let bad = ReaderOptions { fps: Some((5000, 1)), ..ReaderOptions::default() };
    assert!(Bitstream::new(Codec::H264, &bad).is_err());
}

#[test]
fn a_stream_that_says_nothing_of_its_pace_is_dated_by_arrival() {
    // The same pictures with an SPS that has no VUI: cut the vui flag off is
    // not possible byte-wise, so use an SPS the walk cannot read.
    let mut bytes = Vec::new();
    bytes.extend(code(&[0x67, 0x42, 0x00, 0x0a, 0xff], true));
    bytes.extend(code(&hex(PPS), true));
    bytes.extend(code(&slice(true, true, 1), true));
    bytes.extend(code(&slice(false, true, 2), true));
    let mut reader = reader(Codec::H264, &ReaderOptions::default());
    let mut out = Vec::new();
    reader.push(&bytes, &mut out).unwrap();
    reader.finish(&mut out);
    let got = frames(&out);
    assert_eq!(got.len(), 2);
    assert!(got[1].0 > got[0].0);
    assert_eq!(reader.dating(), Dating::Arrival);
    assert!(!reader.paced());
}

#[test]
fn what_is_held_back_at_the_end_comes_out_at_the_end_not_before() {
    let bytes = h264_stream(1, 1);
    let mut reader = reader(Codec::H264, &ReaderOptions::default());
    let mut out = Vec::new();
    reader.push(&bytes, &mut out).unwrap();
    // The last picture waits for the unit after it.
    assert_eq!(frames(&out).len(), 1);
    reader.finish(&mut out);
    assert_eq!(frames(&out).len(), 2);
}

#[test]
fn changed_parameter_sets_at_a_keyframe_announce_the_track_again_and_the_clock_goes_on() {
    let mut bytes = h264_stream(1, 2);
    let mut other = hex(SPS);
    other[3] = 0x0e;
    bytes.extend(code(&other, true));
    bytes.extend(code(&hex(PPS), true));
    bytes.extend(code(&slice(true, true, 1), true));
    bytes.extend(code(&slice(false, true, 1), true));
    let (units, _) = read(Codec::H264, &bytes, 33, &ReaderOptions::default());
    assert_eq!(tracks(&units).len(), 2);
    let times: Vec<i64> = frames(&units).iter().map(|f| f.0).collect();
    assert_eq!(times.len(), 5);
    assert!(times.windows(2).all(|pair| pair[1] > pair[0]), "{times:?}");
}

#[test]
fn more_than_sixty_four_kib_of_garbage_before_the_first_start_code_is_refused_without_echo() {
    let mut reader = reader(Codec::H264, &ReaderOptions::default());
    let mut out = Vec::new();
    let junk = vec![0x41u8; 70_000];
    let mut error = None;
    for piece in junk.chunks(4096) {
        if let Err(e) = reader.push(piece, &mut out) {
            error = Some(e);
            break;
        }
    }
    let text = error.expect("refused").to_string();
    assert!(text.contains("64 KiB"), "{text}");
    assert!(!text.contains("41"), "{text}");
    // A little garbage and then the stream is read.
    let mut bytes = vec![0x41u8; 100];
    bytes.extend(h264_stream(1, 1));
    let (units, _) = read(Codec::H264, &bytes, 1000, &ReaderOptions::default());
    assert_eq!(frames(&units).len(), 2);
    assert!(notes(&units).iter().any(|n| matches!(n, Note::Resync { skipped: 100 })));
}

#[test]
fn a_picture_over_the_bound_is_dropped_and_the_stream_goes_on_at_its_next_keyframe() {
    let options = ReaderOptions { max_frame_bytes: 200, ..ReaderOptions::default() };
    let mut bytes = Vec::new();
    bytes.extend(h264_stream(1, 1));
    let mut big = slice(false, true, 3);
    big.extend(std::iter::repeat_n(0x33u8, 400));
    bytes.extend(code(&big, true));
    bytes.extend(code(&slice(false, true, 4), true));
    bytes.extend(h264_stream(1, 1));
    let (units, _) = read(Codec::H264, &bytes, 77, &options);
    let got = frames(&units);
    // IDR, P | the big one and the P after it are lost | IDR, P.
    assert_eq!(got.iter().map(|f| f.1).collect::<Vec<_>>(), [true, false, true, false]);
    assert!(notes(&units).iter().any(|n| matches!(n, Note::Dropped { .. })));
    // The time of the pictures lost goes by: the second IDR is not the second picture.
    assert!(got[2].0 >= 4 * 3600, "{}", got[2].0);
}

#[test]
fn h265_is_read_with_its_three_parameter_sets() {
    let idr = |first: bool| vec![19 << 1, 0x01, if first { 0x80 } else { 0 }, 0x11, 0x22];
    let trail = |n: u8| vec![1 << 1, 0x01, 0x80, n | 1, 0x22];
    let mut bytes = Vec::new();
    for _ in 0..2 {
        bytes.extend(code(&hex(VPS265), true));
        bytes.extend(code(&hex(SPS265), true));
        bytes.extend(code(&hex(PPS265), true));
        bytes.extend(code(&idr(true), true));
        bytes.extend(code(&trail(1), true));
        bytes.extend(code(&trail(2), false));
    }
    let (units, _) = read(Codec::H265, &bytes, 41, &ReaderOptions::default());
    let list = tracks(&units);
    assert_eq!(list.len(), 1);
    assert!(matches!(list[0].params, CodecParams::H265 { .. }));
    let got = frames(&units);
    assert_eq!(got.len(), 6);
    assert_eq!(got.iter().map(|f| f.1).collect::<Vec<_>>(), [true, false, false, true, false, false]);
    // 30000/1001 from the VUI.
    assert_eq!(got.iter().map(|f| f.0).collect::<Vec<_>>()[..3], [0, 3003, 6006]);
    // An H.265 stream without its VPS is not started.
    let (units, _) = read(Codec::H265, &bytes[hex(VPS265).len() + 4..], 41, &ReaderOptions::default());
    assert_eq!(frames(&units).len(), 3);
}

#[test]
fn the_registry_has_the_readers_of_its_formats_and_refuses_the_others() {
    let registry = Registry::builtin();
    assert!(registry.has(&Format::H264));
    assert!(registry.has(&Format::H265));
    assert!(registry.has(&Format::Adts));
    assert!(registry.has(&Format::Wav));
    assert!(!registry.has(&Format::Flv));
    let built = registry.build(&Format::H264, &ReaderOptions::default());
    assert!(built.is_ok());
}

/// A slice head of an H.264 stream whose SPS says `frame_num_bits`, interlaced:
/// first_mb 0, type 7, pps 0, frame_num 0, field_pic_flag 1, bottom_field_flag.
fn field_slice(frame_num_bits: u32, idr: bool, bottom: bool) -> Vec<u8> {
    let mut bits = String::from("100010001");
    bits.push_str(&"0".repeat(frame_num_bits as usize));
    bits.push('1');
    bits.push(if bottom { '1' } else { '0' });
    bits.push_str("1000000000");
    let bytes: Vec<u8> = bits
        .as_bytes()
        .chunks(8)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 2).unwrap() << (8 - c.len()))
        .collect();
    [vec![if idr { 0x65 } else { 0x41 }], bytes].concat()
}

#[test]
fn field_pictures_are_one_frame_each_and_a_field_lasts_half_the_vuis_frame() {
    let mbaff = hex("67640015ace405043f2e0220000003002000000643e28549");
    let info = crate::sps_timing::h264_sps(&mbaff).unwrap();
    assert!(!info.frame_mbs_only);
    let mut bytes = Vec::new();
    bytes.extend(code(&mbaff, true));
    bytes.extend(code(&hex(PPS), true));
    bytes.extend(code(&field_slice(info.frame_num_bits, true, false), true));
    for n in 0..5 {
        bytes.extend(code(&field_slice(info.frame_num_bits, false, n % 2 == 0), true));
    }
    let (units, _) = read(Codec::H264, &bytes, 13, &ReaderOptions::default());
    let times: Vec<i64> = frames(&units).iter().map(|f| f.0).collect();
    // 25 frames a second in the VUI: a field every 1800 ticks.
    assert_eq!(times, [0, 1800, 3600, 5400, 7200, 9000]);
}
