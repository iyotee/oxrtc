//! The WAV the player reads itself (F12C1, D65): no FFmpeg for it, the same
//! frames at the same pace, a WAV that lies about its size, and a cancel heard
//! while the server is still being asked.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
mod play_support;

use std::sync::Arc;
use std::time::Duration;

use common::ffmpeg;
use oxrtc_core::CancellationToken;
use oxrtc_ffmpeg::{Pacing, PlayInput, PlayLimits};
use play_support::{Body, drain, player, policy, route, stand, tone, wav, wav_of};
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

/// A WAV that oxrtc reads itself needs no FFmpeg: a binary that is not there,
/// the same frames at the same pace.
#[tokio::test(flavor = "multi_thread")]
async fn a_wav_is_played_with_no_ffmpeg_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let nowhere = std::path::PathBuf::from("no-such-ffmpeg-play");
    for (rate, channels, tone_hz) in
        [(8000u32, 1u16, 440.0), (16_000, 1, 440.0), (48_000, 2, 440.0), (44_100, 1, 1000.0)]
    {
        let name = format!("n_{rate}_{channels}.wav");
        std::fs::write(dir.path().join(&name), wav(rate, channels, 2.0, tone_hz)).unwrap();
        let input = PlayInput::classify(&name, Pacing::Auto, &policy(dir.path())).unwrap();
        let started = Instant::now();
        let stream = player(&nowhere, true).play(input, limits(), CancellationToken::new()).await.unwrap();
        assert!(stream.is_native(), "{name}");
        let played = drain(stream).await;
        assert!(played.error.is_none(), "{name}: {:?}", played.error);
        assert!((1.95..=2.05).contains(&played.seconds(16_000)), "{name}: {}", played.seconds(16_000));
        assert!(started.elapsed() >= Duration::from_millis(1900), "{name}: paced, took {:?}", started.elapsed());
        assert!(started.elapsed() < Duration::from_millis(2600), "{name}: took {:?}", started.elapsed());
        assert!(tone(&played.samples()[1000..], 16_000, tone_hz) > 0.8, "{name}");
    }
    // A-law and mu-law, and a volume: the gain is applied.
    for (format, code) in [(6u16, 0xd5u8), (7, 0xff)] {
        let data = vec![code; 8000];
        std::fs::write(dir.path().join("g.wav"), wav_of(format, 8000, 1, 8, &data)).unwrap();
        let played = play(&player(&nowhere, true), "g.wav", Pacing::Auto, dir.path(), limits()).await;
        assert!(played.error.is_none(), "{format}: {:?}", played.error);
        assert!((0.95..=1.05).contains(&played.seconds(16_000)));
    }
    std::fs::write(dir.path().join("v.wav"), wav(16_000, 1, 1.0, 440.0)).unwrap();
    let loud = |v| PlayLimits { volume: Some(v), ..limits() };
    let peak = |p: &play_support::Played| p.samples().iter().map(|s| i32::from(*s).abs()).max().unwrap();
    let normal = play(&player(&nowhere, true), "v.wav", Pacing::Auto, dir.path(), loud(1.0)).await;
    let half = play(&player(&nowhere, true), "v.wav", Pacing::Auto, dir.path(), loud(0.5)).await;
    let mute = play(&player(&nowhere, true), "v.wav", Pacing::Auto, dir.path(), loud(0.0)).await;
    assert!(
        (5800..=6200).contains(&peak(&half)) && peak(&normal) > 11_000 && peak(&mute) == 0,
        "{} {} {}",
        peak(&normal),
        peak(&half),
        peak(&mute)
    );
}

/// A WAV over HTTP is read natively too, when it says it is one; a WAV the
/// native reader leaves alone (24-bit) goes to FFmpeg.
#[tokio::test(flavor = "multi_thread")]
async fn a_wav_over_http_and_one_the_native_reader_leaves_to_ffmpeg() {
    let Some(bin) = ffmpeg() else { return };
    let server = stand(vec![("/a.wav", route("audio/wav", Body::Static(wav(16_000, 1, 1.0, 440.0))))]).await;
    let dir = tempfile::tempdir().unwrap();
    let input = PlayInput::classify(&server.url("/a.wav"), Pacing::Auto, &policy(dir.path())).unwrap();
    // No HTTP client was given: FFmpeg reads it.
    let stream = player(&bin, true).play(input, limits(), CancellationToken::new()).await.unwrap();
    assert!(!stream.is_native());
    assert!(drain(stream).await.error.is_none());
    // A 24-bit file: FFmpeg's.
    let mut data = Vec::new();
    for i in 0..16_000 {
        let v = (f64::sin(2.0 * std::f64::consts::PI * 440.0 * f64::from(i) / 16_000.0) * 3_000_000.0) as i32;
        data.extend_from_slice(&v.to_le_bytes()[..3]);
    }
    std::fs::write(dir.path().join("p24.wav"), wav_of(1, 16_000, 1, 24, &data)).unwrap();
    let input = PlayInput::classify("p24.wav", Pacing::Auto, &policy(dir.path())).unwrap();
    let stream = player(&bin, true).play(input, limits(), CancellationToken::new()).await.unwrap();
    assert!(!stream.is_native());
    let played = drain(stream).await;
    assert!(played.error.is_none(), "{:?}", played.error);
    assert!(tone(&played.samples()[1000..], 16_000, 440.0) > 0.8);
}

/// A WAV that says it holds 4 GB, over a minute of sound: played to its
/// duration limit and not a sample more, with no FFmpeg and with it.
#[tokio::test(flavor = "multi_thread")]
async fn a_wav_that_claims_four_gigabytes_is_cut_at_its_duration() {
    let dir = tempfile::tempdir().unwrap();
    let mut bomb = wav(16_000, 1, 60.0, 440.0);
    bomb[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    bomb[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    std::fs::write(dir.path().join("bomb.wav"), &bomb).unwrap();
    let short = PlayLimits { max_duration: Duration::from_secs(2), ..limits() };
    let nowhere = std::path::PathBuf::from("no-such-ffmpeg-play");
    let native = play(&player(&nowhere, true), "bomb.wav", Pacing::Auto, dir.path(), short.clone()).await;
    assert!(native.error.is_none(), "{:?}", native.error);
    assert!((1.95..=2.05).contains(&native.seconds(16_000)), "native: {}", native.seconds(16_000));
    if let Some(bin) = ffmpeg() {
        let played = play(&player(&bin, false), "bomb.wav", Pacing::Auto, dir.path(), short).await;
        assert!(played.error.is_none(), "{:?}", played.error);
        assert!((1.95..=2.1).contains(&played.seconds(16_000)), "ffmpeg: {}", played.seconds(16_000));
    }
}

/// A WAV over HTTP whose server never answers: a cancel is heard while the
/// player waits for it, not 15 s later.
/// A playlist in `talk.media_dirs` that names a sound outside the directory
/// plays nothing of it (F16 FFIN3 review): the player reads a local file with
/// the single-file demuxers of `ffmpeg:` files, as that policy does, and not
/// with every demuxer of the build. What refuses it on FFmpeg 8.0.1 is also
/// the player's `file` list with no `crypto` (measured: with `file,crypto` and
/// no demuxer list the same playlist reads the outside file), so this test
/// holds the two together: it keeps failing if either is widened alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_local_playlist_naming_a_sound_outside_the_directory_plays_nothing_of_it() {
    let Some(bin) = ffmpeg() else { return };
    let outer = tempfile::tempdir().unwrap();
    let media = outer.path().join("media");
    std::fs::create_dir(&media).unwrap();
    std::fs::write(outer.path().join("secret.wav"), wav(16_000, 1, 1.0, 440.0)).unwrap();
    std::fs::write(media.join("ok.wav"), wav(16_000, 1, 1.0, 440.0)).unwrap();
    let secret = outer.path().join("secret.wav").display().to_string().replace('\\', "/");
    for (name, segment) in [("absolute.m3u8", secret.as_str()), ("relative.m3u8", "../secret.wav")] {
        let list =
            format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:3\n#EXTINF:1,\n{segment}\n#EXT-X-ENDLIST\n");
        std::fs::write(media.join(name), list).unwrap();
        let played = play(&player(&bin, false), name, Pacing::Auto, &media, limits()).await;
        assert!(played.pcm.is_empty(), "{name} played {} bytes of a file outside the directory", played.pcm.len());
    }
    // The sound beside it, by FFmpeg itself, still plays.
    let played = play(&player(&bin, false), "ok.wav", Pacing::Auto, &media, limits()).await;
    assert!(played.error.is_none(), "{:?}", played.error);
    assert!(tone(&played.samples()[1000..], 16_000, 440.0) > 0.8);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_is_heard_while_a_wav_is_being_asked_for() {
    let server = stand(vec![("/slow.wav", route("audio/wav", Body::Silent))]).await;
    let dir = tempfile::tempdir().unwrap();
    let input = PlayInput::classify(&server.url("/slow.wav"), Pacing::Auto, &policy(dir.path())).unwrap();
    let http = native_http();
    let player = player(&std::path::PathBuf::from("no-such-ffmpeg-play"), true).with_audio_http(http);
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        token.cancel();
    });
    let started = Instant::now();
    let error = player.play(input, limits(), cancel).await.unwrap_err();
    assert!(matches!(error, oxrtc_ffmpeg::PlayError::Cancelled), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

fn native_http() -> Arc<dyn oxrtc_ffmpeg::AudioHttp> {
    use oxrtc_core::BoxFuture;
    use oxrtc_ffmpeg::{AudioHttp, HttpBody};
    use oxrtc_http_client::{Bodies, Body as HttpBodyOf, HttpClientConfig, HttpFactory};
    struct Answer(HttpBodyOf);
    impl HttpBody for Answer {
        fn status(&self) -> u16 {
            self.0.status()
        }
        fn content_type(&self) -> Option<&str> {
            self.0.content_type()
        }
        fn chunk(&mut self) -> BoxFuture<'_, Option<Result<bytes::Bytes, oxrtc_core::SourceError>>> {
            Box::pin(self.0.chunk())
        }
    }
    struct Http(Bodies);
    impl AudioHttp for Http {
        fn get(
            &self,
            url: String,
            timeout: Duration,
        ) -> BoxFuture<'static, Result<Box<dyn HttpBody>, oxrtc_core::SourceError>> {
            let bodies = self.0.clone();
            Box::pin(async move { Ok(Box::new(Answer(bodies.get(&url, timeout).await?)) as Box<dyn HttpBody>) })
        }
    }
    Arc::new(Http(HttpFactory::new(HttpClientConfig::default()).bodies()))
}
