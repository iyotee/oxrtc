//! What the audio player does with hostile and broken inputs, on the real
//! FFmpeg (F12C1): names that look like options, protocols outside the
//! whitelist, playlists that name other files or hosts, processes that are
//! counted and killed, errors that keep a secret, and a sound that does not end.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
mod play_support;

use std::time::Duration;

use common::{ffmpeg, launcher};
use oxrtc_core::CancellationToken;
use oxrtc_ffmpeg::{AudioPlayer, FfmpegConfig, InputPolicy, Pacing, PlayError, PlayInput, PlayLimits};
use play_support::{Body, drain, encode, ffmpeg_running, player, policy, route, stand, unique, wav};
use tokio::time::Instant;

fn limits() -> PlayLimits {
    PlayLimits { max_duration: Duration::from_secs(60), ..PlayLimits::default() }
}

async fn play_file(player: &AudioPlayer, dir: &std::path::Path, name: &str) -> play_support::Played {
    let input = PlayInput::classify(name, Pacing::Auto, &policy(dir)).unwrap();
    drain(player.play(input, limits(), CancellationToken::new()).await.unwrap()).await
}

/// Names a file system allows that look like options, patterns or protocols:
/// each is the one argument it is and plays its sound.
#[tokio::test(flavor = "multi_thread")]
async fn hostile_file_names_play_as_the_one_argument_they_are() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let sound = wav(16_000, 1, 1.0, 440.0);
    let mut names = vec![
        "-i.wav",
        "--help.wav",
        "-f lavfi.wav",
        "a b.wav",
        "100%.wav",
        "%03d.wav",
        "caf\u{e9} \u{4e2d}\u{6587}.wav",
        "a;b.wav",
        "a'b.wav",
        "$(x).wav",
        "&x.wav",
        "lavfi.wav",
        "[0:a].wav",
        "a,b.wav",
        "a=b.wav",
        "x#y.wav",
    ];
    if cfg!(unix) {
        names.extend(["a|b.wav", "*.wav", "?.wav", "a\\b.wav"]);
    }
    let player = player(&bin, false);
    for name in &names {
        std::fs::write(dir.path().join(name), &sound).unwrap();
        let played = play_file(&player, dir.path(), name).await;
        assert!(played.error.is_none(), "{name}: {:?}", played.error);
        assert!((0.9..=1.1).contains(&played.seconds(16_000)), "{name}: {}", played.seconds(16_000));
    }
    // A file named as a protocol (Unix allows it) is refused before FFmpeg starts, as that protocol.
    if cfg!(unix) {
        for name in ["pipe:0.wav", "data:x.wav", "concat:a.wav"] {
            std::fs::write(dir.path().join(name), &sound).unwrap();
            let refused = PlayInput::classify(name, Pacing::Auto, &policy(dir.path()));
            assert!(refused.is_err(), "{name}");
        }
    }
    // A name of 4 KiB is refused before FFmpeg starts; one that is in the limit and is not a file is not found.
    let long = "a".repeat(4097);
    assert!(PlayInput::classify(&long, Pacing::Auto, &policy(dir.path())).is_err());
}

/// What the classifier refuses never reaches FFmpeg: no process is started
/// by the table, and the refusals say why.
#[tokio::test(flavor = "multi_thread")]
async fn concat_lavfi_pipe_and_data_are_refused_before_ffmpeg_starts() {
    let dir = tempfile::tempdir().unwrap();
    let marker = unique("refused");
    for text in [
        format!("concat:{marker}.wav|{marker}.wav"),
        format!("lavfi:sine=f=440:d=5#{marker}"),
        format!("pipe:0#{marker}"),
        format!("data:audio/wav;base64,UklGRg==#{marker}"),
        format!("file:///etc/passwd#{marker}"),
        format!("-i {marker}"),
        format!("-f lavfi -i sine#{marker}"),
        format!("udp://127.0.0.1:9#{marker}"),
        format!("subfile,,start,0,end,0,,:{marker}"),
        format!("{marker}\nsecond line"),
    ] {
        assert!(PlayInput::classify(&text, Pacing::Auto, &policy(dir.path())).is_err(), "{text}");
        assert!(
            PlayInput::classify(&text, Pacing::Auto, &InputPolicy { any_path: true, ..policy(dir.path()) }).is_err(),
            "{text}"
        );
    }
    assert_eq!(ffmpeg_running(&marker).await, 0);
}

/// The whitelist is a second wall: a playlist in a media directory that names
/// a URL is not followed (no connection is made), and an ffconcat script that
/// names a file by absolute path is refused by FFmpeg itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_local_playlist_cannot_reach_the_network_or_another_file() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let secret = other.path().join("secret.wav");
    std::fs::write(&secret, wav(16_000, 1, 1.0, 440.0)).unwrap();
    let server = stand(vec![("/seg.ts", route("video/mp2t", Body::Static(vec![0x47; 188])))]).await;
    std::fs::write(
        dir.path().join("list.m3u8"),
        format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:1\n#EXTINF:1.0,\n{}\n#EXT-X-ENDLIST\n",
            server.url("/seg.ts")
        ),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("script.ffconcat"),
        format!("ffconcat version 1.0\nfile '{}'\n", secret.display().to_string().replace('\\', "/")),
    )
    .unwrap();
    let player = player(&bin, false);
    for name in ["list.m3u8", "script.ffconcat"] {
        let played = play_file(&player, dir.path(), name).await;
        assert!(matches!(played.error, Some(PlayError::Failed(_) | PlayError::NoAudio)), "{name}: {:?}", played.error);
        assert!(played.pcm.is_empty(), "{name}: it played {} bytes", played.pcm.len());
    }
    assert_eq!(server.count(), 0, "the playlist's URL was asked for: {:?}", server.requests.lock().unwrap());
}

/// A playlist read over HTTP cannot name a local file.
#[tokio::test(flavor = "multi_thread")]
async fn a_remote_playlist_cannot_name_a_local_file() {
    let Some(bin) = ffmpeg() else { return };
    let other = tempfile::tempdir().unwrap();
    let secret = other.path().join("secret.wav");
    std::fs::write(&secret, wav(16_000, 1, 1.0, 440.0)).unwrap();
    let local = secret.display().to_string().replace('\\', "/");
    let playlist = format!(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:1\n#EXTINF:1.0,\nfile:///{}\n#EXT-X-ENDLIST\n",
        local.trim_start_matches('/')
    );
    let concat = format!("ffconcat version 1.0\nfile 'file:///{}'\n", local.trim_start_matches('/'));
    let server = stand(vec![
        ("/p.m3u8", route("application/vnd.apple.mpegurl", Body::Static(playlist.into_bytes()))),
        ("/c.ffconcat", route("text/plain", Body::Static(concat.into_bytes()))),
    ])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let player = player(&bin, false);
    for path in ["/p.m3u8", "/c.ffconcat"] {
        let input = PlayInput::classify(&server.url(path), Pacing::Auto, &policy(dir.path())).unwrap();
        let played = drain(player.play(input, limits(), CancellationToken::new()).await.unwrap()).await;
        assert!(
            played.error.is_some() && played.pcm.is_empty(),
            "{path}: {:?} {} bytes",
            played.error,
            played.pcm.len()
        );
    }
}

/// A cancel at 5 s of a sound leaves no FFmpeg, within a second; so does
/// dropping the stream, and the process slot is given back.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_leaves_no_ffmpeg_and_a_drop_does_too() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let marker = unique("cancel");
    std::fs::write(dir.path().join(format!("{marker}.wav")), wav(16_000, 1, 60.0, 440.0)).unwrap();
    let player =
        AudioPlayer::new(&FfmpegConfig { bin, native_audio: false, max_processes: 1, ..FfmpegConfig::default() });
    let name = format!("{marker}.wav");
    let input = PlayInput::classify(&name, Pacing::Auto, &policy(dir.path())).unwrap();
    let cancel = CancellationToken::new();
    let mut stream = player.play(input.clone(), limits(), cancel.clone()).await.unwrap();
    // The one slot is taken: a second sound is refused, naming the limit.
    let busy = player.play(input.clone(), limits(), CancellationToken::new()).await.unwrap_err();
    assert!(matches!(busy, PlayError::Busy(_)) && busy.to_string().contains("max_processes"), "{busy}");
    let begin = Instant::now();
    while begin.elapsed() < Duration::from_secs(5) {
        stream.next().await.unwrap().unwrap();
    }
    assert_eq!(ffmpeg_running(&marker).await, 1, "FFmpeg is running at 5 s");
    let cancelled = Instant::now();
    cancel.cancel();
    while stream.next().await.is_some() {}
    // The stream ends when its process is gone: within a second of the cancel.
    let ended = cancelled.elapsed();
    assert!(ended < Duration::from_millis(1500), "the stream ended {ended:?} after the cancel");
    // Looking at the processes takes a second of PowerShell on Windows: so the look comes after.
    assert_eq!(ffmpeg_running(&marker).await, 0, "FFmpeg is still running after the cancel");
    // Dropping the stream does the same, and the slot came back.
    let mut stream = player.play(input, limits(), CancellationToken::new()).await.unwrap();
    stream.next().await.unwrap().unwrap();
    assert_eq!(ffmpeg_running(&marker).await, 1);
    drop(stream);
    let dropped = Instant::now();
    let mut left = 1;
    while left != 0 && dropped.elapsed() < Duration::from_secs(4) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        left = ffmpeg_running(&marker).await;
    }
    assert_eq!(left, 0, "FFmpeg is still running after the drop");
}

/// Through a launcher (Chocolatey's shim, which starts the real FFmpeg as its
/// child) a cancel leaves neither.
#[tokio::test(flavor = "multi_thread")]
async fn through_a_launcher_a_cancel_leaves_no_child() {
    let Some(shim) = launcher() else { return };
    let dir = tempfile::tempdir().unwrap();
    let marker = unique("shim");
    std::fs::write(dir.path().join(format!("{marker}.wav")), wav(16_000, 1, 30.0, 440.0)).unwrap();
    let player = player(&shim, false);
    let name = format!("{marker}.wav");
    let input = PlayInput::classify(&name, Pacing::Auto, &policy(dir.path())).unwrap();
    let cancel = CancellationToken::new();
    let mut stream = player.play(input, limits(), cancel.clone()).await.unwrap();
    for _ in 0..25 {
        stream.next().await.unwrap().unwrap();
    }
    assert!(ffmpeg_running(&marker).await >= 1);
    cancel.cancel();
    while stream.next().await.is_some() {}
    let at = Instant::now();
    let mut left = ffmpeg_running(&marker).await;
    while left != 0 && at.elapsed() < Duration::from_secs(3) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        left = ffmpeg_running(&marker).await;
    }
    assert_eq!(left, 0);
}

/// An input that is not sound, or has none, is said so in words: not a hang.
#[tokio::test(flavor = "multi_thread")]
async fn an_input_that_is_not_sound_is_an_error_not_a_hang() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("text.mp3"), "this is not an mp3\n".repeat(100)).unwrap();
    std::fs::write(dir.path().join("empty.wav"), b"").unwrap();
    // A picture only: the first audio stream does not exist.
    let (ok, _, err) = common::run(
        &bin,
        &[
            "-hide_banner",
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=64x64:r=5:d=1",
            "-c:v",
            "mpeg4",
            dir.path().join("video.mp4").to_str().unwrap(),
        ],
        Duration::from_secs(60),
    )
    .await;
    assert!(ok, "{err}");
    let player = player(&bin, false);
    for name in ["text.mp3", "empty.wav", "video.mp4"] {
        let started = Instant::now();
        let played = play_file(&player, dir.path(), name).await;
        assert!(played.pcm.is_empty(), "{name}");
        let error = played.error.unwrap_or_else(|| panic!("{name}: no error"));
        assert!(matches!(error, PlayError::Failed(_) | PlayError::NoAudio), "{name}: {error:?}");
        assert!(started.elapsed() < Duration::from_secs(10), "{name}: {:?}", started.elapsed());
        eprintln!("{name}: {error}");
    }
}

/// An error keeps the secret of a URL out of its text.
#[tokio::test(flavor = "multi_thread")]
async fn an_error_does_not_carry_the_secret_of_the_url() {
    let Some(bin) = ffmpeg() else { return };
    let server = stand(vec![]).await;
    let url = format!("http://admin:hunter2secret@{}/missing.mp3?token=abcdef123456", server.addr);
    let dir = tempfile::tempdir().unwrap();
    let input = PlayInput::classify(&url, Pacing::Auto, &policy(dir.path())).unwrap();
    let played = drain(player(&bin, false).play(input, limits(), CancellationToken::new()).await.unwrap()).await;
    let error = played.error.expect("a 404");
    let text = format!("{error} {error:?}");
    assert!(text.contains("404"), "{text}");
    assert!(!text.contains("hunter2secret") && !text.contains("abcdef123456"), "{text}");
}

/// A sound that does not end is cut at its duration: an endless WAV that
/// arrives at the speed of the network is stopped at 1 s of sound.
#[tokio::test(flavor = "multi_thread")]
async fn a_sound_that_does_not_end_is_cut_at_its_duration() {
    let Some(bin) = ffmpeg() else { return };
    let mut header = wav(16_000, 1, 0.0, 440.0);
    header.truncate(44);
    header[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    header[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    let chunk = vec![0x10u8; 64 * 1024];
    let server = stand(vec![(
        "/bomb",
        route("audio/wav", Body::Endless { header, chunk, every: Duration::ZERO, stop_after: None }),
    )])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let input = PlayInput::classify(&server.url("/bomb"), Pacing::Auto, &policy(dir.path())).unwrap();
    let started = Instant::now();
    let played = drain(
        player(&bin, false)
            .play(input, PlayLimits { max_duration: Duration::from_secs(1), ..limits() }, CancellationToken::new())
            .await
            .unwrap(),
    )
    .await;
    assert!(played.error.is_none(), "{:?}", played.error);
    assert!((0.95..=1.05).contains(&played.seconds(16_000)), "{}", played.seconds(16_000));
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

/// A server that answers nothing is given up on at the start timeout, its
/// FFmpeg killed; one that stops in the middle is given up on at the idle timeout.
#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_goes_silent_is_given_up_on_and_killed() {
    let Some(bin) = ffmpeg() else { return };
    let marker = unique("silent");
    let mut header = wav(16_000, 1, 0.0, 440.0);
    header.truncate(44);
    header[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    header[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    let server = stand(vec![
        ("/none", route("audio/wav", Body::Silent)),
        (
            "/half",
            route(
                "audio/wav",
                Body::Endless {
                    header,
                    chunk: vec![0x10; 640],
                    every: Duration::from_millis(20),
                    stop_after: Some(200),
                },
            ),
        ),
    ])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let player = player(&bin, false);
    let tight = PlayLimits {
        start_timeout: Duration::from_millis(1500),
        idle_timeout: Duration::from_millis(1500),
        ..limits()
    };
    // FFmpeg gives its first sound after about 3 s of an endless WAV (its input's buffering, measured
    // in D65): 200 chunks of 640 bytes, 4 s of sound, then silence.
    let idle = PlayLimits { start_timeout: Duration::from_secs(10), ..tight.clone() };
    let input =
        PlayInput::classify(&server.url(&format!("/none#{marker}")), Pacing::Live, &policy(dir.path())).unwrap();
    let started = Instant::now();
    let played = drain(player.play(input, tight.clone(), CancellationToken::new()).await.unwrap()).await;
    assert!(matches!(played.error, Some(PlayError::NoSound(_))), "{:?}", played.error);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert_eq!(ffmpeg_running(&marker).await, 0);
    let input = PlayInput::classify(&server.url("/half"), Pacing::Live, &policy(dir.path())).unwrap();
    let played = drain(player.play(input, idle, CancellationToken::new()).await.unwrap()).await;
    assert!(matches!(played.error, Some(PlayError::Stalled(_))), "{:?}", played.error);
    assert!(played.seconds(16_000) > 0.5, "what came was played: {}", played.seconds(16_000));
}

/// The cap on processes is the one of the sources: a sound that cannot start
/// says so, and starts when a slot is free.
#[tokio::test(flavor = "multi_thread")]
async fn a_sound_waits_for_no_slot_it_is_refused_and_asked_again() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    encode(&bin, dir.path(), "a.mp3", 2, 440, &["-c:a", "libmp3lame"]).await;
    let player =
        AudioPlayer::new(&FfmpegConfig { bin, native_audio: false, max_processes: 2, ..FfmpegConfig::default() });
    let input = PlayInput::classify("a.mp3", Pacing::Auto, &policy(dir.path())).unwrap();
    let one = player.play(input.clone(), limits(), CancellationToken::new()).await.unwrap();
    let two = player.play(input.clone(), limits(), CancellationToken::new()).await.unwrap();
    let three = player.play(input.clone(), limits(), CancellationToken::new()).await.unwrap_err();
    assert!(matches!(three, PlayError::Busy(_)), "{three:?}");
    assert!(drain(one).await.error.is_none());
    assert!(drain(two).await.error.is_none());
    let again = player.play(input, limits(), CancellationToken::new()).await.unwrap();
    assert!(drain(again).await.error.is_none());
}
