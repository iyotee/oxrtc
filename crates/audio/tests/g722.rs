//! The G.722 encoder against FFmpeg's: the same input coded by both, both
//! bit streams decoded by FFmpeg's decoder.

mod common;

use oxrtc_audio::g722::{Decoder, Encoder};

fn ours(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::new();
    Encoder::new().encode(samples, &mut out);
    out
}

fn decode(bin: &std::path::PathBuf, coded: &[u8]) -> Vec<i16> {
    common::s16le(&common::run(bin, &["-f", "g722"], &["-f", "s16le", "-ar", "16000", "-ac", "1"], coded))
}

/// Every code equal to FFmpeg's (its encoder without trellis search codes as
/// the recommendation does), and the decoded sound as close to the input:
/// about 30 dB on these tones, the codec's own.
#[test]
fn tones_are_coded_as_ffmpeg_codes_them() {
    let Some(bin) = common::ffmpeg() else { return };
    let input = common::tones(16_000, 2.0, 6000.0);
    let reference = common::run(
        &bin,
        &["-f", "s16le", "-ar", "16000", "-ac", "1"],
        &["-c:a", "g722", "-f", "g722"],
        &common::to_s16le(&input),
    );
    let mine = ours(&input);
    assert_eq!(mine.len(), reference.len());
    let same = mine.iter().zip(&reference).filter(|(a, b)| a == b).count();
    let share = same as f64 / mine.len() as f64;
    let ours_decoded = decode(&bin, &mine);
    let theirs_decoded = decode(&bin, &reference);
    // The codec's delay: the two QMFs, 23 samples, compared at the best of a few.
    let best = |decoded: &[i16]| {
        (0..48).map(|lag| common::snr_db(&input, decoded.get(lag..).unwrap_or_default())).fold(f64::MIN, f64::max)
    };
    let (snr_ours, snr_theirs) = (best(&ours_decoded), best(&theirs_decoded));
    eprintln!("codes equal {:.1} %, SNR ours {snr_ours:.1} dB, FFmpeg's {snr_theirs:.1} dB", share * 100.0);
    assert!(snr_ours > 20.0, "{snr_ours}");
    assert!(snr_ours > snr_theirs - 0.5, "ours {snr_ours} dB, FFmpeg's {snr_theirs} dB");
    assert_eq!(same, mine.len(), "{:.2} % of the codes equal", share * 100.0);
}

#[test]
fn silence_is_coded_as_ffmpeg_codes_it() {
    let Some(bin) = common::ffmpeg() else { return };
    let input = vec![0i16; 3200];
    let reference = common::run(
        &bin,
        &["-f", "s16le", "-ar", "16000", "-ac", "1"],
        &["-c:a", "g722", "-f", "g722"],
        &common::to_s16le(&input),
    );
    assert_eq!(ours(&input), reference);
}

/// What our decoder gives for `coded`.
fn ours_decoded(coded: &[u8]) -> Vec<i16> {
    let mut out = Vec::new();
    Decoder::new().decode(coded, &mut out);
    out
}

/// The whole stream, sample for sample, as FFmpeg's decoder gives it.
fn assert_decodes_as_ffmpeg(name: &str, coded: &[u8]) {
    let Some(bin) = common::ffmpeg() else { return };
    let reference = decode(&bin, coded);
    let mine = ours_decoded(coded);
    assert_eq!(mine.len(), reference.len(), "{name}: length");
    assert_eq!(mine.len(), coded.len() * 2, "{name}: two samples a byte");
    let first = mine.iter().zip(&reference).position(|(a, b)| a != b);
    assert_eq!(first, None, "{name}: first differing sample");
}

/// A deterministic pseudo-random byte stream (xorshift), 10 s of coded sound.
fn noise_bytes(count: usize, seed: u64) -> Vec<u8> {
    let mut state = seed;
    (0..count)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

/// 10 s of each test signal, coded by FFmpeg's encoder (so the decoder is
/// held to FFmpeg's own bit stream) and by ours: every sample equal.
#[test]
fn every_test_signal_decodes_as_ffmpeg_decodes_it() {
    let Some(bin) = common::ffmpeg() else { return };
    let tones = common::tones(16_000, 10.0, 7000.0);
    let silence = vec![0i16; 160_000];
    let square: Vec<i16> = (0..160_000).map(|i| if (i / 5) % 2 == 0 { i16::MAX } else { i16::MIN }).collect();
    let loud_noise: Vec<i16> = noise_bytes(320_000, 7).chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
    for (name, signal) in [("tones", &tones), ("silence", &silence), ("square", &square), ("noise", &loud_noise)] {
        let theirs = common::run(
            &bin,
            &["-f", "s16le", "-ar", "16000", "-ac", "1"],
            &["-c:a", "g722", "-f", "g722"],
            &common::to_s16le(signal),
        );
        assert_decodes_as_ffmpeg(&format!("{name} coded by FFmpeg"), &theirs);
        assert_decodes_as_ffmpeg(&format!("{name} coded by oxrtc"), &ours(signal));
    }
}

/// Bytes that no encoder writes reach every code of both bands, every
/// predictor state and every saturation: the decoder still equals FFmpeg's.
#[test]
fn arbitrary_bytes_decode_as_ffmpeg_decodes_them() {
    for seed in [1, 0x9e37_79b9, 0xdead_beef_cafe] {
        assert_decodes_as_ffmpeg(&format!("random bytes {seed:x}"), &noise_bytes(80_000, seed));
    }
    assert_decodes_as_ffmpeg("all 0xff", &[0xff; 80_000]);
    assert_decodes_as_ffmpeg("all 0x00", &[0x00; 80_000]);
    let ramp: Vec<u8> = (0..80_000).map(|i| (i % 256) as u8).collect();
    assert_decodes_as_ffmpeg("every byte in turn", &ramp);
}

/// A tone through our encoder and decoder comes back as it went in, within
/// the codec's noise, at the delay of the two filters.
#[test]
fn a_tone_goes_round_the_codec() {
    let input = common::tones(16_000, 2.0, 6000.0);
    let decoded = ours_decoded(&ours(&input));
    let best =
        (0..48).map(|lag| common::snr_db(&input, decoded.get(lag..).unwrap_or_default())).fold(f64::MIN, f64::max);
    eprintln!("round trip SNR {best:.1} dB");
    assert!(best > 20.0, "{best}");
}
