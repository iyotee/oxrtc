//! The slate's sound read by real FFmpeg (the real path): every codec the
//! generators make, every rate, channel count and AAC channel configuration
//! the plan names, decoded with `-xerror` to samples that are all zero (within
//! the codec's own floor: A-law 8, G.722 3). Skipped when FFmpeg is absent;
//! where `OXRTC_NO_SKIP` is set (CI) a skip is a failure.
#![allow(missing_docs, dead_code, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "../../rtsp-server/tests/common/tools.rs"]
mod tools;

use std::path::Path;
use std::time::Duration;

use oxrtc_core::aac::RATES;
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};
use oxrtc_mp4::{Options, Writer};
use oxrtc_slate::audio::{Silence, SilenceFrame, aac_lc_config};

/// Seconds of silence each case makes.
const SECONDS: u64 = 3;

/// The frames of `track` for `SECONDS` seconds.
fn frames(track: &TrackInfo) -> (Silence, Vec<SilenceFrame>) {
    let mut silence = Silence::new(track).unwrap();
    let mut out = Vec::new();
    let mut now = Duration::ZERO;
    while now < Duration::from_secs(SECONDS) {
        silence.poll(now, &mut out);
        now += Duration::from_millis(5);
    }
    (silence, out)
}

/// What FFmpeg decoded, as signed samples of `width` bytes.
struct Decoded {
    samples: Vec<i64>,
}

impl Decoded {
    fn loudest(&self) -> u64 {
        self.samples.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0)
    }
}

/// Decodes `input` (read with `before`, the input options) to `format`
/// (`s16le` or `s32le`), failing on any message FFmpeg prints.
async fn decode(dir: &Path, before: &[&str], input: &Path, format: &str) -> Decoded {
    let ffmpeg = tools::ffmpeg().unwrap();
    let out = dir.join(format!("out-{format}.raw"));
    let mut args: Vec<&str> = vec!["-v", "error", "-xerror"];
    args.extend_from_slice(before);
    let (input_text, out_text) = (input.to_str().unwrap().to_owned(), out.to_str().unwrap().to_owned());
    args.extend_from_slice(&["-i", &input_text, "-f", format, "-y", &out_text]);
    let (ok, _, err) = tools::run(&ffmpeg, &args, Duration::from_secs(60)).await;
    assert!(ok && err.trim().is_empty(), "ffmpeg {args:?}: {err}");
    let bytes = std::fs::read(&out).unwrap();
    let samples = if format == "s16le" {
        bytes.as_chunks::<2>().0.iter().map(|b| i64::from(i16::from_le_bytes(*b))).collect()
    } else {
        bytes.as_chunks::<4>().0.iter().map(|b| i64::from(i32::from_le_bytes(*b))).collect()
    };
    Decoded { samples }
}

/// The frames' bytes in one file.
fn raw(dir: &Path, name: &str, frames: &[SilenceFrame]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, frames.iter().flat_map(|f| f.data.to_vec()).collect::<Vec<u8>>()).unwrap();
    path
}

#[tokio::test]
async fn pcm_and_g711_decode_to_silence_at_every_rate_and_channel_count() {
    if tools::ffmpeg().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // (codec, raw demuxer, output format, loudest allowed)
    let cases = [
        (Codec::Pcmu, "mulaw", "s16le", 0u64),
        (Codec::Pcma, "alaw", "s16le", 8),
        (Codec::L16, "s16be", "s16le", 0),
        (Codec::L24, "s24be", "s32le", 0),
        (Codec::L8, "u8", "s16le", 0),
    ];
    for (codec, demuxer, format, floor) in cases {
        for rate in [8000u32, 16_000, 22_050, 44_100, 48_000] {
            for channels in [1u16, 2, 6] {
                let track = TrackInfo::audio(codec, rate, channels);
                let (silence, out) = frames(&track);
                let path = raw(dir.path(), "in.raw", &out);
                let (rate_text, channels_text) = (rate.to_string(), channels.to_string());
                let before = ["-f", demuxer, "-ar", &rate_text, "-ac", &channels_text];
                let decoded = decode(dir.path(), &before, &path, format).await;
                let expected = out.len() * usize::try_from(rate / 50).unwrap() * usize::from(channels);
                assert_eq!(decoded.samples.len(), expected, "{codec:?} {rate} Hz {channels} ch: every frame decoded");
                let _ = &silence;
                assert!(decoded.loudest() <= floor, "{codec:?} {rate} Hz {channels} ch: {}", decoded.loudest());
            }
        }
    }
}

#[tokio::test]
async fn g722_decodes_to_almost_nothing() {
    if tools::ffmpeg().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (_, out) = frames(&TrackInfo::audio(Codec::G722, 8000, 1));
    let path = raw(dir.path(), "in.g722", &out);
    let decoded = decode(dir.path(), &["-f", "g722"], &path, "s16le").await;
    assert_eq!(decoded.samples.len(), out.len() * 320);
    assert!(decoded.loudest() <= 3, "{}", decoded.loudest());
}

/// A fragmented MP4 of one track of `out`, as the MP4 egress writes it.
fn mp4(track: &TrackInfo, out: &[SilenceFrame]) -> Vec<u8> {
    let mut writer = Writer::new(std::slice::from_ref(track), Options::default()).unwrap();
    let mut file = writer.init_segment().to_vec();
    for f in out {
        let frame = Frame::new(0, f.pts, true, f.data.clone());
        if let Some(fragment) = writer.push_decoded(0, &frame, f.pts).unwrap() {
            file.extend_from_slice(&fragment.bytes);
        }
    }
    if let Some(fragment) = writer.flush().unwrap() {
        file.extend_from_slice(&fragment.bytes);
    }
    file
}

#[tokio::test]
async fn opus_decodes_to_silence_mono_and_stereo() {
    if tools::ffmpeg().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for channels in [1u16, 2] {
        let track = TrackInfo::audio(Codec::Opus, 48_000, channels);
        let (_, out) = frames(&track);
        let path = dir.path().join("opus.mp4");
        std::fs::write(&path, mp4(&track, &out)).unwrap();
        let decoded = decode(dir.path(), &[], &path, "s16le").await;
        let expected = out.len() * 960 * usize::from(channels);
        assert!(
            decoded.samples.len().abs_diff(expected) <= 2 * 960 * usize::from(channels),
            "{} of {expected}",
            decoded.samples.len()
        );
        assert!(decoded.samples.len() > expected / 2);
        assert_eq!(decoded.loudest(), 0, "{channels} channels");
    }
}

#[tokio::test]
async fn aac_decodes_to_silence_for_every_channel_configuration_and_rate_index() {
    if tools::ffmpeg().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for index in 0..=12u8 {
        for channels in 1..=7u8 {
            // Every rate with one channel configuration, every configuration at 48 kHz and 44.1 kHz.
            if !(matches!(channels, 1 | 2) || matches!(index, 3 | 4)) {
                continue;
            }
            let rate = RATES[usize::from(index)];
            let mut track = TrackInfo::audio(Codec::Aac, rate, u16::from(channels));
            track.params = CodecParams::Aac { config: aac_lc_config(index, channels).unwrap() };
            let (_, out) = frames(&track);
            let path = dir.path().join("aac.mp4");
            std::fs::write(&path, mp4(&track, &out)).unwrap();
            let decoded = decode(dir.path(), &[], &path, "s16le").await;
            let per_frame = 1024 * if channels == 7 { 8 } else { usize::from(channels) };
            let expected = out.len() * per_frame;
            assert!(
                decoded.samples.len().abs_diff(expected) <= 2 * per_frame,
                "rate {rate} cfg {channels}: {} of {expected}",
                decoded.samples.len()
            );
            assert!(decoded.samples.len() > expected / 2);
            assert_eq!(decoded.loudest(), 0, "rate {rate} configuration {channels}");
        }
    }
}

#[tokio::test]
async fn mpeg_audio_layers_two_and_three_decode_to_silence() {
    if tools::ffmpeg().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // (layer, MPEG-2 flag, rate, channels)
    let cases = [
        (3u8, false, 44_100u32, 2u16),
        (3, false, 48_000, 1),
        (3, false, 32_000, 2),
        (2, false, 44_100, 2),
        (2, false, 48_000, 1),
        (3, true, 22_050, 1),
        (3, true, 24_000, 2),
        (3, true, 16_000, 2),
        (2, true, 22_050, 2),
        (3, true, 11_025, 1),
        (3, true, 8_000, 1),
    ];
    for (layer, mpeg2, rate, channels) in cases {
        let mut track = TrackInfo::audio(Codec::MpegAudio, 90_000, channels);
        track.params = CodecParams::MpegAudio { layer, mpeg2, sample_rate: rate };
        let (silence, out) = frames(&track);
        let path = raw(dir.path(), "in.mp3", &out);
        let decoded = decode(dir.path(), &["-f", "mp3"], &path, "s16le").await;
        let per_frame = if layer == 3 && mpeg2 { 576 } else { 1152 } * usize::from(channels);
        let expected = out.len() * per_frame;
        let label =
            format!("layer {layer} mpeg2 {mpeg2} {rate} Hz {channels} ch: {} of {expected}", decoded.samples.len());
        assert!(decoded.samples.len().abs_diff(expected) <= 2 * per_frame, "{label}");
        assert!(!decoded.samples.is_empty(), "{label}");
        assert_eq!(decoded.loudest(), 0, "{label}");
        // The frames' durations follow the RTP clock the slate announces.
        assert_eq!(silence.track().clock_rate, 90_000);
    }
}
