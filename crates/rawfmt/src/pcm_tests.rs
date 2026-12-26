use super::*;
use crate::reader::ReaderOptions;
use crate::registry::Registry;

fn read(format: Format, chunk: usize, bytes: &[u8]) -> Vec<Unit> {
    let mut reader = Registry::builtin().build(&format, &ReaderOptions::default()).unwrap();
    let mut out = Vec::new();
    for piece in bytes.chunks(chunk.max(1)) {
        reader.push(piece, &mut out).unwrap();
        assert!(reader.held() < 20_000);
    }
    reader.finish(&mut out);
    out
}

fn frames(units: &[Unit]) -> Vec<(i64, Vec<u8>)> {
    units.iter().filter_map(|u| if let Unit::Frame(f) = u { Some((f.pts, f.data.to_vec())) } else { None }).collect()
}

fn pcmu() -> Format {
    Format::RawPcm { kind: PcmKind::Mulaw, rate: 8000, channels: 1 }
}

#[test]
fn g711_is_cut_in_twenty_milliseconds_dated_by_samples() {
    let bytes: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
    let units = read(pcmu(), 333, &bytes);
    let Unit::Tracks(tracks) = &units[0] else { panic!("{units:?}") };
    assert_eq!((tracks[0].codec, tracks[0].clock_rate, tracks[0].channels), (Codec::Pcmu, 8000, 1));
    let got = frames(&units);
    // 6 frames of 160 bytes and a last one of 40.
    assert_eq!(got.iter().map(|f| f.1.len()).collect::<Vec<_>>(), vec![160, 160, 160, 160, 160, 160, 40]);
    assert_eq!(got.iter().map(|f| f.0).collect::<Vec<_>>(), vec![0, 160, 320, 480, 640, 800, 960]);
    assert_eq!(got.iter().flat_map(|f| f.1.clone()).collect::<Vec<_>>(), bytes);
}

#[test]
fn the_cut_does_not_change_the_frames() {
    let bytes: Vec<u8> = (0..4000u32).map(|i| (i * 7 % 256) as u8).collect();
    let reference = frames(&read(pcmu(), 4000, &bytes));
    for chunk in [1, 3, 159, 160, 161, 999] {
        assert_eq!(frames(&read(pcmu(), chunk, &bytes)), reference, "chunk {chunk}");
    }
}

#[test]
fn l16_keeps_stereo_pairs_whole_and_alaw_has_its_codec() {
    let l16 = Format::parse_hint("l16/16000/2").unwrap();
    let bytes: Vec<u8> = (0..2000u32).map(|i| i as u8).collect();
    let units = read(l16, 7, &bytes);
    let Unit::Tracks(tracks) = &units[0] else { panic!() };
    assert_eq!((tracks[0].codec, tracks[0].clock_rate, tracks[0].channels), (Codec::L16, 16_000, 2));
    let got = frames(&units);
    // 20 ms of 16 kHz stereo 16-bit: 320 samples, 1280 bytes; 2000 bytes: one frame and 720.
    assert_eq!(got.iter().map(|f| f.1.len()).collect::<Vec<_>>(), vec![1280, 720]);
    assert_eq!(got[1].0, 320);
    // No swap: the hint names the core's big-endian form.
    assert_eq!(got[0].1[0..4], bytes[0..4]);
    let alaw = read(Format::parse_hint("pcma").unwrap(), 160, &[0xd5; 320]);
    let Unit::Tracks(tracks) = &alaw[0] else { panic!() };
    assert_eq!(tracks[0].codec, Codec::Pcma);
}

#[test]
fn an_odd_trailing_byte_of_l16_is_dropped_and_an_empty_stream_gives_nothing() {
    let units = read(Format::parse_hint("l16").unwrap(), 10, &[1u8; 321]);
    let got = frames(&units);
    assert_eq!(got.iter().map(|f| f.1.len()).collect::<Vec<_>>(), vec![320]);
    assert!(read(pcmu(), 10, &[]).is_empty());
}

#[test]
fn rates_that_are_not_a_multiple_of_fifty_keep_exact_time() {
    let bytes = vec![0u8; 220 * 2 * 3];
    let units = read(Format::RawPcm { kind: PcmKind::L16, rate: 11_025, channels: 1 }, 100, &bytes);
    let got = frames(&units);
    assert_eq!(got.iter().map(|f| f.0).collect::<Vec<_>>(), vec![0, 220, 440]);
}
