use oxrtc_core::Codec;

use super::*;
use crate::reader::ReaderOptions;
use crate::registry::Registry;

/// A WAV file: `tag` the format tag, samples as given; `size` the declared data size.
fn wav(tag: u16, bits: u16, rate: u32, channels: u16, data: &[u8], size: Option<u32>) -> Vec<u8> {
    let align = channels * bits / 8;
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
    out.extend_from_slice(&align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&size.unwrap_or(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn read(chunk: usize, bytes: &[u8]) -> Result<Vec<Unit>, RawError> {
    let mut reader = Registry::builtin().build(&Format::Wav, &ReaderOptions::default()).unwrap();
    let mut out = Vec::new();
    for piece in bytes.chunks(chunk) {
        reader.push(piece, &mut out)?;
    }
    reader.finish(&mut out);
    Ok(out)
}

fn frames(units: &[Unit]) -> Vec<(i64, Vec<u8>)> {
    units.iter().filter_map(|u| if let Unit::Frame(f) = u { Some((f.pts, f.data.to_vec())) } else { None }).collect()
}

#[test]
fn pcm16_is_swapped_to_l16_and_dated_by_samples() {
    // 8 kHz mono, 480 samples counting up: 3 frames of 160.
    let samples: Vec<u8> = (0..480u16).flat_map(u16::to_le_bytes).collect();
    let units = read(100, &wav(1, 16, 8000, 1, &samples, None)).unwrap();
    let Unit::Tracks(tracks) = &units[0] else { panic!("{units:?}") };
    assert_eq!((tracks[0].codec, tracks[0].clock_rate, tracks[0].channels), (Codec::L16, 8000, 1));
    let got = frames(&units);
    assert_eq!(got.iter().map(|f| f.0).collect::<Vec<_>>(), vec![0, 160, 320]);
    let be: Vec<u8> = (0..480u16).flat_map(u16::to_be_bytes).collect();
    assert_eq!(got.iter().flat_map(|f| f.1.clone()).collect::<Vec<_>>(), be);
}

#[test]
fn stereo_48k_gives_960_sample_frames() {
    let samples = vec![0x11u8; 48_000 / 50 * 4 * 2 + 12];
    let units = read(4096, &wav(1, 16, 48_000, 2, &samples, None)).unwrap();
    let Unit::Tracks(tracks) = &units[0] else { panic!() };
    assert_eq!((tracks[0].clock_rate, tracks[0].channels), (48_000, 2));
    let got = frames(&units);
    assert_eq!(got.iter().map(|f| f.1.len()).collect::<Vec<_>>(), vec![3840, 3840, 12]);
    assert_eq!(got[2].0, 1920);
}

#[test]
fn alaw_and_mulaw_pass_through_with_their_codecs() {
    for (tag, codec) in [(6u16, Codec::Pcma), (7, Codec::Pcmu)] {
        let data: Vec<u8> = (0..400u16).map(|i| i as u8).collect();
        let units = read(33, &wav(tag, 8, 8000, 1, &data, None)).unwrap();
        let Unit::Tracks(tracks) = &units[0] else { panic!() };
        assert_eq!(tracks[0].codec, codec);
        let got: Vec<u8> = frames(&units).into_iter().flat_map(|f| f.1).collect();
        assert_eq!(got, data);
    }
}

#[test]
fn a_pipe_with_an_unknown_size_is_read_to_its_end() {
    let data = vec![0x22u8; 640];
    let units = read(50, &wav(1, 16, 8000, 1, &data, Some(0xFFFF_FFFF))).unwrap();
    assert_eq!(frames(&units).len(), 2);
    // And a declared size smaller than what follows ends the data there.
    let mut short = wav(1, 16, 8000, 1, &data, Some(320));
    short.extend_from_slice(b"LIST\x04\0\0\0abcd");
    let units = read(50, &short).unwrap();
    assert_eq!(frames(&units).iter().map(|f| f.1.len()).sum::<usize>(), 320);
}

#[test]
fn what_the_core_cannot_carry_is_refused_with_the_reason_and_no_bytes() {
    for (tag, bits, why) in [(1u16, 8u16, "8-bit"), (1, 24, "24-bit"), (3, 32, "32-bit"), (0x11, 4, "format 17")] {
        let error = read(64, &wav(tag, bits, 8000, 1, &[0; 64], None)).unwrap_err();
        let RawError::Unsupported(text) = error else { panic!("{error:?}") };
        assert!(text.contains(why), "{text}");
    }
    let RawError::Protocol(text) = read(8, b"RIFX....WAVEfmt ").unwrap_err() else { panic!() };
    assert!(!text.contains("RIFX"));
}

#[test]
fn the_cut_does_not_change_the_frames() {
    let data: Vec<u8> = (0..2000u32).map(|i| (i * 13) as u8).collect();
    let bytes = wav(1, 16, 16_000, 1, &data, None);
    let reference = frames(&read(bytes.len(), &bytes).unwrap());
    for chunk in [1, 5, 44, 321, 1000] {
        assert_eq!(frames(&read(chunk, &bytes).unwrap()), reference, "chunk {chunk}");
    }
}
