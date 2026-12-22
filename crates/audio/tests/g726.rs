//! G.726 against FFmpeg's `g726` (big-endian, ITU I.366.2) and `g726le`
//! (little-endian), the encoder and the decoder, at 16, 24, 32 and 40 kbit/s.

mod common;

use oxrtc_audio::g726::{Decoder, Encoder, Packing, Rate};

/// FFmpeg's codec and container names of a packing.
fn name(packing: Packing) -> &'static str {
    match packing {
        Packing::Le => "g726le",
        Packing::Be => "g726",
    }
}

fn ours(rate: Rate, packing: Packing, samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::new();
    Encoder::new(rate, packing).encode(samples, &mut out);
    out
}

fn ours_decoded(rate: Rate, packing: Packing, coded: &[u8]) -> Vec<i16> {
    let mut out = Vec::new();
    Decoder::new(rate, packing).decode(coded, &mut out);
    out
}

fn ffmpeg_encoded(bin: &std::path::PathBuf, rate: Rate, packing: Packing, samples: &[i16]) -> Vec<u8> {
    let bits = rate.bits().to_string();
    common::run(
        bin,
        &["-f", "s16le", "-ar", "8000", "-ac", "1"],
        &["-c:a", name(packing), "-code_size", &bits, "-ar", "8000", "-f", name(packing)],
        &common::to_s16le(samples),
    )
}

fn ffmpeg_decoded(bin: &std::path::PathBuf, rate: Rate, packing: Packing, coded: &[u8]) -> Vec<i16> {
    let bits = rate.bits().to_string();
    common::s16le(&common::run(
        bin,
        &["-f", name(packing), "-code_size", &bits, "-ar", "8000", "-ac", "1"],
        &["-f", "s16le", "-ar", "8000", "-ac", "1"],
        coded,
    ))
}

/// A deterministic pseudo-random byte stream (xorshift).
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

/// 20 s at 8 kHz of what the codec is fed: speech-like (a few partials
/// under a slow envelope), silence, a full-scale square, a modem-like tone
/// that stops (the tone and transition detectors), and white noise. Every
/// length is a multiple of 8 so that every rate ends on a whole byte.
fn signals() -> Vec<(&'static str, Vec<i16>)> {
    let speech: Vec<i16> = (0..160_000)
        .map(|i| {
            let t = f64::from(i) / 8000.0;
            let envelope = 0.5 + 0.5 * (t * 3.1).sin();
            let voice = (t * 2.0 * std::f64::consts::PI * 180.0).sin() * 0.6
                + (t * 2.0 * std::f64::consts::PI * 740.0).sin() * 0.25
                + (t * 2.0 * std::f64::consts::PI * 2300.0).sin() * 0.1;
            (voice * envelope * 12_000.0) as i16
        })
        .collect();
    let silence = vec![0i16; 16_000];
    let square: Vec<i16> = (0..16_000).map(|i| if (i / 5) % 2 == 0 { i16::MAX } else { i16::MIN }).collect();
    let modem: Vec<i16> = (0..80_000)
        .map(|i| {
            if i < 40_000 {
                ((f64::from(i) * 2.0 * std::f64::consts::PI * 1800.0 / 8000.0).sin() * 9000.0) as i16
            } else {
                0
            }
        })
        .collect();
    let noise: Vec<i16> =
        noise_bytes(320_000, 7).as_chunks::<2>().0.iter().map(|&pair| i16::from_le_bytes(pair)).collect();
    vec![
        ("speech", speech),
        ("silence", silence),
        ("square", square),
        ("modem tone and silence", modem),
        ("noise", noise),
    ]
}

/// Every code word equal to FFmpeg's, at every rate and in both packings.
#[test]
fn the_encoder_codes_as_ffmpeg_codes() {
    let Some(bin) = common::ffmpeg() else { return };
    for rate in Rate::ALL {
        for packing in [Packing::Le, Packing::Be] {
            for (label, signal) in signals() {
                let reference = ffmpeg_encoded(&bin, rate, packing, &signal);
                let mine = ours(rate, packing, &signal);
                assert_eq!(mine.len(), reference.len(), "{label} {rate:?} {packing:?}: length");
                let first = mine.iter().zip(&reference).position(|(a, b)| a != b);
                assert_eq!(first, None, "{label} {rate:?} {packing:?}: first differing byte");
            }
        }
    }
}

/// Every sample equal to FFmpeg's decoder's, on what FFmpeg's encoder
/// writes and on bytes that no encoder writes. Two things are held apart:
///
/// - Where the signal is beyond 16 bits (a full-scale square makes the coder
///   overshoot; random bytes do it all the time) FFmpeg keeps the low 16 bits
///   of the value bounded to +-65535, a click of the other sign, and ours
///   saturates: both are held to their own rule, sample for sample.
/// - Once the reconstructed signal leaves 16 bits (four times 14) FFmpeg's
///   own floating format overflows its logarithm table (`av_log2_16bit` of a
///   value above 65535 reads beyond it) and its state is no longer a rule to
///   follow: a stream that random bytes drive there is compared up to there.
///   Everything FFmpeg's encoder writes stays below, and is compared whole.
#[test]
fn the_decoder_decodes_as_ffmpeg_decodes() {
    let Some(bin) = common::ffmpeg() else { return };
    let (mut compared, mut wrapped) = (0usize, 0usize);
    for rate in Rate::ALL {
        for packing in [Packing::Le, Packing::Be] {
            let mut streams: Vec<(String, bool, Vec<u8>)> = Vec::new();
            for (label, signal) in signals() {
                streams.push((format!("{label} coded by FFmpeg"), true, ffmpeg_encoded(&bin, rate, packing, &signal)));
            }
            for seed in [1, 0x9e37_79b9, 0xdead_beef_cafe] {
                streams.push((format!("random bytes {seed:x}"), false, noise_bytes(80_000, seed)));
            }
            streams.push(("all 0xff".into(), false, vec![0xff; 40_000]));
            streams.push(("all 0x00".into(), false, vec![0x00; 40_000]));
            streams.push(("every byte in turn".into(), false, (0..40_000).map(|i| (i % 256) as u8).collect()));
            for (label, whole, coded) in streams {
                let reference = ffmpeg_decoded(&bin, rate, packing, &coded);
                let mut wide = Decoder::new(rate, packing);
                let mut saturating = Decoder::new(rate, packing);
                let codes = oxrtc_audio::g726::unpack(&coded, rate, packing);
                assert_eq!(codes.len(), reference.len(), "{label} {rate:?} {packing:?}: length");
                let mut used = 0;
                for (at, (&code, &theirs)) in codes.iter().zip(&reference).enumerate() {
                    let value = wide.decode_code_wide(code);
                    assert_eq!(
                        theirs,
                        value.clamp(-65535, 65535) as i16,
                        "{label} {rate:?} {packing:?}: FFmpeg's sample {at}"
                    );
                    let mine = saturating.decode_code(code);
                    assert_eq!(
                        i32::from(mine),
                        value.clamp(-32768, 32767),
                        "{label} {rate:?} {packing:?}: sample {at}"
                    );
                    wrapped += usize::from(i32::from(theirs) != i32::from(mine));
                    used += 1;
                    if value.abs() >= 65535 {
                        break;
                    }
                }
                compared += used;
                if whole {
                    assert_eq!(used, codes.len(), "{label} {rate:?} {packing:?}: FFmpeg's own stream compared whole");
                }
            }
        }
    }
    eprintln!("{compared} samples compared, {wrapped} where FFmpeg wraps and ours saturates");
    assert!(compared > 2_000_000, "{compared}");
}

/// A tone through our encoder and decoder comes back within the codec's
/// noise: the higher the rate, the better.
#[test]
fn a_tone_goes_round_the_codec() {
    let input = common::tones(8_000, 2.0, 3000.0);
    let mut last = f64::MIN;
    for rate in Rate::ALL {
        let decoded = ours_decoded(rate, Packing::Le, &ours(rate, Packing::Le, &input));
        let snr = common::snr_db(&input, &decoded);
        eprintln!("{rate:?}: SNR {snr:.1} dB");
        assert!(snr > last, "{rate:?}: {snr} after {last}");
        last = snr;
    }
    assert!(last > 20.0, "{last}");
}
