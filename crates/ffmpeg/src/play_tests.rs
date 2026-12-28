//! Tests of the player's units: FFmpeg's argument vector, the limits, the
//! error texts, and the player with no FFmpeg at all (a WAV read natively).
//! The real FFmpeg is in crates/ffmpeg/tests/play.rs.

use std::time::Duration;

use super::*;
use crate::play_args::{FILE_PROTOCOL, URL_PROTOCOLS};
use crate::play_input::{InputPolicy, Pacing};

fn url(text: &str, pacing: Pacing) -> PlayInput {
    PlayInput::classify(text, pacing, &InputPolicy::default()).unwrap()
}

fn pair<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str)
}

#[test]
fn a_file_over_http_is_played_at_its_rate_with_the_whitelist_and_one_input() {
    let args = play_args(&url("http://example.com/a.mp3", Pacing::Auto), &PlayLimits::default());
    assert_eq!(args.first().map(String::as_str), Some("-hide_banner"));
    assert!(args.contains(&"-nostdin".to_owned()) && args.contains(&"-re".to_owned()));
    assert!(!args.contains(&"-fflags".to_owned()));
    assert_eq!(pair(&args, "-protocol_whitelist"), Some(URL_PROTOCOLS));
    // A stream over HTTP may be a playlist: the single-file demuxer list is for local files.
    assert_eq!(pair(&args, "-format_whitelist"), None);
    assert_eq!(pair(&args, "-i"), Some("http://example.com/a.mp3"));
    // The whitelist is named before the input it governs.
    let at = |flag: &str| args.iter().position(|a| a == flag).unwrap();
    assert!(at("-protocol_whitelist") < at("-i") && at("-re") < at("-i"));
    // Audio only, the first audio stream, mono, 16 kHz, bounded, raw to the pipe.
    for flag in ["-vn", "-sn", "-dn"] {
        assert!(args.contains(&flag.to_owned()), "{flag}");
    }
    assert_eq!(pair(&args, "-map"), Some("0:a:0"));
    assert_eq!(pair(&args, "-ac"), Some("1"));
    assert_eq!(pair(&args, "-ar"), Some("16000"));
    assert_eq!(pair(&args, "-t"), Some("600.000"));
    assert_eq!(pair(&args, "-f"), Some("s16le"));
    assert_eq!(args.last().map(String::as_str), Some("pipe:1"));
    assert!(!args.iter().any(|a| a.is_empty()));
}

#[test]
fn a_live_input_is_not_slowed_and_is_not_buffered() {
    let args = play_args(&url("http://example.com/live", Pacing::Live), &PlayLimits::default());
    assert!(!args.contains(&"-re".to_owned()), "a live input must not be delayed by -re: {args:?}");
    assert_eq!(pair(&args, "-fflags"), Some("nobuffer"));
    assert_eq!(pair(&args, "-flags"), Some("low_delay"));
    let rtsp = play_args(&url("rtsp://127.0.0.1:8554/cam?audio", Pacing::Auto), &PlayLimits::default());
    assert!(!rtsp.contains(&"-re".to_owned()));
    assert_eq!(pair(&rtsp, "-rtsp_transport"), Some("tcp"));
    assert_eq!(pair(&rtsp, "-i"), Some("rtsp://127.0.0.1:8554/cam?audio"));
}

#[test]
fn a_local_file_reads_the_file_protocol_only() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("-evil one.wav"), b"RIFF").unwrap();
    let policy = InputPolicy { media_dirs: vec![dir.path().to_owned()], ..InputPolicy::default() };
    let input = PlayInput::classify("-evil one.wav", Pacing::Auto, &policy).unwrap();
    let limits = PlayLimits { looped: true, volume: Some(0.5), rate: 8000, ..PlayLimits::default() };
    let args = play_args(&input, &limits);
    assert_eq!(pair(&args, "-protocol_whitelist"), Some(FILE_PROTOCOL));
    assert_eq!(pair(&args, "-format_whitelist"), Some(crate::protocols::FILE_DEMUXERS));
    assert!(args.contains(&"-re".to_owned()));
    assert_eq!(pair(&args, "-stream_loop"), Some("-1"));
    assert_eq!(pair(&args, "-af"), Some("volume=0.500"));
    assert_eq!(pair(&args, "-ar"), Some("8000"));
    let given = pair(&args, "-i").unwrap();
    assert!(!given.starts_with('-') && given.ends_with("-evil one.wav"), "{given}");
    // Only a file loops: not a URL.
    let args = play_args(&url("http://example.com/a.mp3", Pacing::Auto), &limits);
    assert!(!args.contains(&"-stream_loop".to_owned()));
}

#[test]
fn every_argument_after_i_is_a_fixed_word_or_a_number_of_this_module_s() {
    let hostile = [
        "http://example.com/a;b|c$d&e%20g?x=-i&y=-f",
        "http://example.com/-i",
        "http://example.com/%0a-i%20x",
        "https://example.com/",
        "rtsp://user:p@ss@127.0.0.1/-vf",
    ];
    for text in hostile {
        let args = play_args(&url(text, Pacing::Auto), &PlayLimits::default());
        let i = args.iter().position(|a| a == "-i").unwrap();
        assert_eq!(args.get(i + 1).map(String::as_str), Some(text), "one argument, as written");
        assert_eq!(args.iter().filter(|a| a.as_str() == text).count(), 1);
        let after = args.get(i + 2..).unwrap();
        for word in after {
            assert!(
                matches!(
                    word.as_str(),
                    "-vn"
                        | "-sn"
                        | "-dn"
                        | "-map"
                        | "0:a:0"
                        | "-ac"
                        | "1"
                        | "-ar"
                        | "-t"
                        | "-flush_packets"
                        | "-f"
                        | "s16le"
                        | "pipe:1"
                ) || word.parse::<f64>().is_ok(),
                "{word}"
            );
        }
    }
}

#[test]
fn the_limits_that_cannot_be_played_are_refused_naming_what_is_wrong() {
    for rate in [0, 7999, 48001, u32::MAX] {
        let error = PlayLimits { rate, ..PlayLimits::default() }.check().unwrap_err();
        assert!(error.contains(&rate.to_string()) && error.contains("8000"), "{error}");
    }
    for rate in [8000, 16_000, 24_000, 44_100, 48_000] {
        assert!(PlayLimits { rate, ..PlayLimits::default() }.check().is_ok());
    }
    for volume in [-0.1, 4.1, f32::NAN, f32::INFINITY] {
        assert!(PlayLimits { volume: Some(volume), ..PlayLimits::default() }.check().is_err(), "{volume}");
    }
    for volume in [0.0, 1.0, 4.0] {
        assert!(PlayLimits { volume: Some(volume), ..PlayLimits::default() }.check().is_ok());
    }
}

#[test]
fn the_duration_is_held_within_its_bounds_and_the_byte_cap_follows_it() {
    let at = |d: Duration| PlayLimits { max_duration: d, ..PlayLimits::default() };
    assert_eq!(at(Duration::ZERO).duration(), Duration::from_millis(100));
    assert_eq!(at(Duration::from_secs(30)).duration(), Duration::from_secs(30));
    assert_eq!(at(Duration::MAX).duration(), Duration::from_secs(24 * 3600));
    // 30 s at 16 kHz mono 16-bit is 960 000 bytes; a second more is the cap.
    assert_eq!(at(Duration::from_secs(30)).byte_cap(), 31 * 16_000 * 2);
    let huge = PlayLimits { rate: 48_000, ..at(Duration::MAX) };
    assert_eq!(huge.byte_cap(), (24 * 3600 + 1) * 48_000 * 2);
    let args = play_args(&url("http://example.com/a", Pacing::Auto), &at(Duration::MAX));
    assert_eq!(pair(&args, "-t"), Some("86400.000"));
}

#[tokio::test]
async fn playing_with_limits_that_cannot_be_played_starts_nothing() {
    let player = AudioPlayer::new(&FfmpegConfig { bin: "no-such-ffmpeg-play".into(), ..FfmpegConfig::default() });
    let input = url("http://example.com/a.mp3", Pacing::Auto);
    let error = player
        .play(input, PlayLimits { rate: 1, ..PlayLimits::default() }, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(error, PlayError::Limits(_)), "{error}");
}

#[tokio::test]
async fn a_missing_ffmpeg_names_the_key_and_a_full_process_cap_is_busy() {
    let config = FfmpegConfig { bin: "no-such-ffmpeg-play".into(), native_audio: false, ..FfmpegConfig::default() };
    let player = AudioPlayer::new(&config);
    let input = url("http://example.com/a.mp3", Pacing::Auto);
    let error = player.play(input.clone(), PlayLimits::default(), CancellationToken::new()).await.unwrap_err();
    assert!(matches!(error, PlayError::Spawn(_)), "{error:?}");
    assert!(error.to_string().contains("ffmpeg.bin"), "{error}");
    // The cap: the slot is given back when the process did not start.
    let full = AudioPlayer::new(&FfmpegConfig { max_processes: 1, ..config });
    let _held = full.limiter.try_acquire().unwrap();
    let error = full.play(input, PlayLimits::default(), CancellationToken::new()).await.unwrap_err();
    assert!(matches!(error, PlayError::Busy(_)), "{error:?}");
}

#[test]
fn a_secret_of_the_input_is_not_in_an_error_text() {
    let input = url("rtsp://admin:hunter2@camera.example/stream?token=abc", Pacing::Auto);
    assert!(!format!("{input} {input:?}").contains("hunter2"));
}
