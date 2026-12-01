//! The audio player on the real FFmpeg (F12C1): the formats a sound comes
//! in, a file over HTTP with and without Range, the clock (30 s take 30 s),
//! a live input that is not delayed, and the WAV that needs no FFmpeg at all.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
mod play_support;

use std::sync::Arc;
use std::time::Duration;

use common::{Clip, Harness, ffmpeg};
use oxrtc_core::CancellationToken;
use oxrtc_ffmpeg::{Pacing, PlayInput, PlayLimits};
use play_support::{Body, drain, encode, player, policy, route, stand, tone, wav};
use tokio::time::Instant;

fn limits() -> PlayLimits {
    PlayLimits { max_duration: Duration::from_secs(120), ..PlayLimits::default() }
}

async fn play(
    player: &oxrtc_ffmpeg::AudioPlayer,
    text: &str,
    pacing: Pacing,
    dir: &std::path::Path,
    limits: PlayLimits,
) -> play_support::Played {
    let input = PlayInput::classify(text, pacing, &policy(dir)).unwrap();
    let stream = player.play(input, limits, CancellationToken::new()).await.unwrap();
    drain(stream).await
}

/// MP3, M4A, Ogg Opus, FLAC and WAV (8 and 48 kHz, stereo) each play their
/// seconds of sound at their tone, in 20 ms frames, in the time they take.
#[tokio::test(flavor = "multi_thread")]
async fn every_format_plays_its_duration_at_its_tone_in_that_time() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut files = [
        encode(&bin, dir.path(), "a.mp3", 3, 440, &["-c:a", "libmp3lame"]).await,
        encode(&bin, dir.path(), "a.m4a", 3, 440, &["-c:a", "aac"]).await,
        encode(&bin, dir.path(), "a.opus", 3, 440, &["-c:a", "libopus"]).await,
        encode(&bin, dir.path(), "a.flac", 3, 440, &["-c:a", "flac"]).await,
        encode(&bin, dir.path(), "a_8k.wav", 3, 440, &["-ar", "8000", "-c:a", "pcm_s16le"]).await,
        encode(&bin, dir.path(), "a_48k.wav", 3, 440, &["-ar", "48000", "-c:a", "pcm_s16le"]).await,
        encode(&bin, dir.path(), "a_stereo.wav", 3, 440, &["-ac", "2", "-c:a", "pcm_s16le"]).await,
    ];
    files.sort();
    let player = Arc::new(player(&bin, false));
    let dir_path = dir.path().to_owned();
    let runs: Vec<_> = files
        .iter()
        .map(|f| {
            let (player, name, dir) =
                (player.clone(), f.file_name().unwrap().to_str().unwrap().to_owned(), dir_path.clone());
            tokio::spawn(async move {
                let started = Instant::now();
                let played = play(&player, &name, Pacing::Auto, &dir, limits()).await;
                (name, started.elapsed(), played)
            })
        })
        .collect();
    for run in runs {
        let (name, took, played) = run.await.unwrap();
        assert!(played.error.is_none(), "{name}: {:?}", played.error);
        let seconds = played.seconds(16_000);
        assert!((2.85..=3.15).contains(&seconds), "{name}: {seconds} s of sound");
        assert!((2.8..=8.0).contains(&took.as_secs_f64()), "{name}: took {took:?} for 3 s of sound");
        assert!(
            played.pcm.chunks(640).take(played.frames.saturating_sub(1)).all(|c| c.len() == 640),
            "{name}: 20 ms frames"
        );
        let samples = played.samples();
        let middle = &samples[8000..samples.len() - 8000];
        assert!(tone(middle, 16_000, 440.0) > 0.85, "{name}: a tone of 440 Hz, {}", tone(middle, 16_000, 440.0));
        assert!(tone(middle, 16_000, 880.0) < 0.05, "{name}");
    }
}

/// The player is a PlayStream of frames a reader may use as it likes: the
/// offsets of the frames are the sound's own clock.
#[tokio::test(flavor = "multi_thread")]
async fn the_offsets_of_the_frames_are_the_clock_of_the_sound() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("t.wav"), wav(16_000, 1, 1.0, 440.0)).unwrap();
    let input = PlayInput::classify("t.wav", Pacing::Auto, &policy(dir.path())).unwrap();
    let mut stream = player(&bin, false).play(input, limits(), CancellationToken::new()).await.unwrap();
    assert_eq!(stream.rate(), 16_000);
    assert!(!stream.is_native());
    let mut offsets = Vec::new();
    while let Some(item) = stream.next().await {
        offsets.push(item.unwrap().offset);
    }
    assert!(offsets.len() >= 49, "{}", offsets.len());
    for (i, at) in offsets.iter().enumerate() {
        assert_eq!(*at, Duration::from_millis(20 * i as u64));
    }
}

/// A speaker may want 8 kHz: the rate asked is the rate of the frames.
#[tokio::test(flavor = "multi_thread")]
async fn the_speaker_s_rate_is_the_rate_of_the_frames() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("t.wav"), wav(44_100, 2, 2.0, 440.0)).unwrap();
    for rate in [8000, 48_000] {
        let played =
            play(&player(&bin, false), "t.wav", Pacing::Auto, dir.path(), PlayLimits { rate, ..limits() }).await;
        assert!(played.error.is_none(), "{:?}", played.error);
        assert!((1.9..=2.1).contains(&played.seconds(rate)), "{rate}: {}", played.seconds(rate));
        assert_eq!(played.pcm.chunks(2 * rate as usize / 50).next().map(<[u8]>::len), Some(2 * rate as usize / 50));
        assert!(tone(&played.samples()[2000..], rate, 440.0) > 0.85);
    }
}

/// A file over HTTP, with Range (an M4A whose index is at its end is read by
/// seeking) and without (a server that ignores Range: FFmpeg reads on to the
/// index): every one plays.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_over_http_plays_with_range_and_without() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mp3 = std::fs::read(encode(&bin, dir.path(), "a.mp3", 2, 440, &["-c:a", "libmp3lame"]).await).unwrap();
    let m4a_end = std::fs::read(encode(&bin, dir.path(), "e.m4a", 2, 440, &["-c:a", "aac"]).await).unwrap();
    let m4a_first =
        std::fs::read(encode(&bin, dir.path(), "f.m4a", 2, 440, &["-c:a", "aac", "-movflags", "+faststart"]).await)
            .unwrap();
    let ranged = |t, b| play_support::Route { ranges: true, ..route(t, Body::Static(b)) };
    let server = stand(vec![
        ("/mp3-range", ranged("audio/mpeg", mp3.clone())),
        ("/mp3-plain", route("audio/mpeg", Body::Static(mp3))),
        ("/end-range", ranged("audio/mp4", m4a_end.clone())),
        ("/end-plain", route("audio/mp4", Body::Static(m4a_end))),
        ("/first-plain", route("audio/mp4", Body::Static(m4a_first))),
    ])
    .await;
    let player = player(&bin, false);
    let empty = tempfile::tempdir().unwrap();
    for path in ["/mp3-range", "/mp3-plain", "/end-range", "/end-plain", "/first-plain"] {
        let started = Instant::now();
        let played = play(&player, &server.url(path), Pacing::Auto, empty.path(), limits()).await;
        assert!(played.error.is_none(), "{path}: {:?}", played.error);
        assert!((1.85..=2.15).contains(&played.seconds(16_000)), "{path}: {}", played.seconds(16_000));
        assert!(tone(&played.samples()[4000..], 16_000, 440.0) > 0.85, "{path}");
        assert!(started.elapsed() >= Duration::from_millis(1800), "{path}: a file is read at its own rate");
    }
    let seen = server.requests.lock().unwrap().clone();
    let ranged = |path: &str| seen.iter().any(|l| l.starts_with(&format!("GET {path} ")) && !l.ends_with("range=none"));
    assert!(ranged("/end-range"), "the index at the end is reached with a Range: {seen:?}");
    assert!(ranged("/end-plain"), "a server that ignores Range was asked and read on: {seen:?}");
}

/// 30 s of sound take 30 s, first frame to last, within 1 %: five runs at
/// once. A long test, run on its own: `cargo test --test play -- --ignored`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes 30 s of wall clock; run on its own"]
async fn thirty_seconds_of_sound_take_thirty_seconds_five_runs() {
    pacing_of(30, 5, 0.01).await;
}

/// The same with 4 s, three runs: a clock that is within 2.5 % on a busy machine.
#[tokio::test(flavor = "multi_thread")]
async fn the_clock_holds_over_four_seconds() {
    pacing_of(4, 3, 0.025).await;
}

async fn pacing_of(seconds: u32, runs: usize, tolerance: f64) {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = encode(&bin, dir.path(), "long.mp3", seconds, 440, &["-c:a", "libmp3lame"]).await;
    let name = path.file_name().unwrap().to_str().unwrap().to_owned();
    let player = Arc::new(player(&bin, false));
    let tasks: Vec<_> = (0..runs)
        .map(|_| {
            let (player, name, dir) = (player.clone(), name.clone(), dir.path().to_owned());
            tokio::spawn(async move { play(&player, &name, Pacing::Auto, &dir, limits()).await })
        })
        .collect();
    for (run, task) in tasks.into_iter().enumerate() {
        let played = task.await.unwrap();
        assert!(played.error.is_none(), "{:?}", played.error);
        // First frame to last: the sound's length less the last frame.
        let sound = played.seconds(16_000) - 0.02;
        let ratio = played.span() / sound;
        eprintln!(
            "pacing: run {run}: {sound:.3} s of sound, first frame to last {:.3} s, ratio {ratio:.4}",
            played.span()
        );
        assert!(
            (1.0 - tolerance..=1.0 + tolerance).contains(&ratio),
            "run {run}: {} s of sound in {} s ({ratio})",
            sound,
            played.span()
        );
    }
}

/// A live input is not delayed: an endless WAV that arrives in real time
/// (20 ms of sound every 20 ms) leaves the player within a fraction of a
/// second of arriving, and the lag does not grow.
#[tokio::test(flavor = "multi_thread")]
async fn a_live_input_arrives_as_it_is_made() {
    let Some(bin) = ffmpeg() else { return };
    let header = {
        let mut h = wav(16_000, 1, 0.0, 440.0);
        h.truncate(44);
        h[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        h[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        h
    };
    let chunk: Vec<u8> = (0..320).flat_map(|i| (((i % 32) as i16 - 16) * 400).to_le_bytes()).collect();
    let server = stand(vec![(
        "/live",
        route("audio/wav", Body::Endless { header, chunk, every: Duration::from_millis(20), stop_after: None }),
    )])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let input = PlayInput::classify(&server.url("/live"), Pacing::Live, &policy(dir.path())).unwrap();
    assert!(!input.realtime());
    let mut stream = player(&bin, false)
        .play(input, PlayLimits { max_duration: Duration::from_secs(8), ..limits() }, CancellationToken::new())
        .await
        .unwrap();
    let mut lags = Vec::new();
    let mut i = 0u32;
    while let Some(item) = stream.next().await {
        item.unwrap();
        let connected = server.first.lock().unwrap().unwrap();
        // The sound of the i-th frame handed out was made at connected + 20 ms (i + 1) plus the
        // frames the ring let go before it: they are the oldest, so each one pushes the
        // frame after it a step later in the sound.
        let made = connected + Duration::from_millis(20 * (u64::from(i) + 1 + stream.dropped()));
        lags.push(Instant::now().saturating_duration_since(made));
        i += 1;
        if i >= 200 {
            break;
        }
    }
    let dropped = stream.dropped();
    drop(stream);
    assert!(i >= 200, "{i} frames");
    // FFmpeg gives the sound of its probe at once, the backlog of its start: the first sound is
    // late by that; what follows catches up, and the steady lag is what a live sound has.
    let steady = &lags[150..];
    let worst = steady.iter().max().unwrap();
    let mean: Duration = steady.iter().sum::<Duration>() / steady.len() as u32;
    eprintln!("live: first lag {:?}, steady mean {mean:?} worst {worst:?}, dropped {dropped}", lags[0]);
    // FFmpeg's own floor on this input (its probe of an endless WAV): go2rtc's flags leave 3.7 s.
    assert!(*worst < Duration::from_millis(1800), "the sound is {worst:?} behind");
    assert!(mean < Duration::from_millis(1500), "the sound is {mean:?} behind on average");
    assert!(lags[0] < Duration::from_secs(4), "the first sound came {:?} after it was made", lags[0]);
}

/// The sound of another camera of this server, read over RTSP as it is made.
#[tokio::test(flavor = "multi_thread")]
async fn the_sound_of_another_stream_of_this_server_is_live() {
    let Some(bin) = ffmpeg() else { return };
    let h = Harness::start_native(&bin, vec![("mic", Clip::pcma())], &[], None).await;
    h.stream("mic_src", &["clip:mic"]);
    let url = format!("rtsp://{}/mic_src", h.addr);
    let dir = tempfile::tempdir().unwrap();
    let input = PlayInput::classify(&url, Pacing::Auto, &policy(dir.path())).unwrap();
    assert!(!input.realtime(), "another stream is live");
    let mut stream = player(&bin, false)
        .play(
            input,
            PlayLimits { max_duration: Duration::from_secs(6), rate: 8000, ..limits() },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let start = Instant::now();
    let mut at = Vec::new();
    while let Some(item) = stream.next().await {
        item.unwrap();
        at.push(start.elapsed());
        if at.len() >= 150 {
            break;
        }
    }
    drop(stream);
    assert!(at.len() >= 150, "{} frames", at.len());
    assert!(at[0] < Duration::from_secs(4), "the first sound came after {:?}", at[0]);
    // Not held to a clock, not held back: what came as a burst at the start (FFmpeg's probe) is
    // cut to the backlog, the rest comes as it is made.
    let drift = at[149] - at[0];
    assert!((Duration::from_millis(2200)..=Duration::from_millis(3500)).contains(&drift), "{drift:?} for 149 frames");
}
