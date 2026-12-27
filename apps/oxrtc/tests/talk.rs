//! A sound played on a speaker, on the real path (F12C2): the API's routes in
//! process with the binary's own `Playback` over this machine's FFmpeg, a real
//! file made by FFmpeg, and an in-memory speaker that records what the camera
//! would receive. What is not real here is the camera: the RTSP talker is F12A3,
//! and the end-to-end run with a speaker over RTSP waits for it. Skipped (and
//! passed) without FFmpeg.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use oxrtc::backends::Playback;
use oxrtc_api::{ApiState, Auth};
use oxrtc_core::talk_testing::{FakeSpeaker, SpeakerFactory, SpeakerFixture};
use oxrtc_core::{CancellationToken, Codec, Drivers, Hub, Limits, TalkFormat};
use oxrtc_ffmpeg::{AudioPlayer, FfmpegConfig, InputPolicy};
use tokio::net::TcpListener;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";

struct Rig {
    addr: SocketAddr,
    speaker: Arc<FakeSpeaker>,
    stop: CancellationToken,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// An API with a stream `cam` whose speaker takes A-law at 8 kHz, playing through the real player.
async fn rig(tools: &Tools, media_dirs: Vec<std::path::PathBuf>) -> Rig {
    let speaker = FakeSpeaker::new(vec![TalkFormat::new(Codec::Pcma, 8000, 1)]);
    let factory = Arc::new(SpeakerFactory::default());
    factory.add("cam", speaker.clone());
    let mut drivers = Drivers::new();
    drivers.register(factory);
    let hub = Hub::new(drivers, Limits::default());
    hub.upsert("cam", &["speaker:cam"]).unwrap();
    let player = AudioPlayer::new(&FfmpegConfig { bin: tools.ffmpeg.clone(), ..FfmpegConfig::default() });
    let playback = Playback { player: Arc::new(player), policy: InputPolicy { media_dirs, ..InputPolicy::default() } };
    let auth = Auth::Credentials { basic: Some((USER.into(), PASS.into())), bearer: None };
    let state = ApiState::new(hub, "test", auth).with_playback(Arc::new(playback));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    tokio::spawn(oxrtc_api::serve(listener, oxrtc_api::router(state), stop.clone()));
    Rig { addr, speaker, stop }
}

async fn call(rig: &Rig, method: &str, target: &str) -> Reply {
    Request::new(method, target).auth(USER, PASS).send(rig.addr).await
}

/// A mono 16 kHz WAV of `seconds` of a sine at `hertz`, made by FFmpeg.
fn tone(tools: &Tools, path: &std::path::Path, hertz: u32, seconds: u32) {
    let status = std::process::Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency={hertz}:duration={seconds}:sample_rate=16000"))
        .args(["-ac", "1"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

/// Signal power at `hertz` in `samples` at 8 kHz (a Goertzel filter).
fn power(samples: &[i16], hertz: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * hertz / 8000.0;
    let (mut s1, mut s2) = (0.0_f64, 0.0_f64);
    for x in samples {
        let s = f64::from(*x) + 2.0 * w.cos() * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    s1 * s1 + s2 * s2 - 2.0 * w.cos() * s1 * s2
}

async fn wait(limit: Duration, mut check: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_real_file_reaches_the_speaker_at_its_duration_its_pitch_and_its_pace() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg not found") };
    let dir = temp_dir("talk-real");
    tone(&tools, &dir.join("beep.wav"), 440, 3);
    let rig = rig(&tools, vec![dir.clone()]).await;

    let started = Instant::now();
    let reply = call(&rig, "POST", "/api/ffmpeg?dst=cam&file=beep.wav").await;
    assert_eq!((reply.status, reply.text().as_str()), (200, ""), "{}", reply.text());
    let listed = call(&rig, "GET", "/api/talk").await.json();
    assert_eq!(listed[0]["speaker_format"], "pcma/8000");
    assert_eq!(listed[0]["origin"], "file");
    assert!(
        wait(Duration::from_secs(8), || rig.speaker.received().len() >= 145).await,
        "{}",
        rig.speaker.received().len()
    );
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(2700) && took <= Duration::from_millis(4500), "paced in real time: {took:?}");
    let mut gone = false;
    for _ in 0..100 {
        if call(&rig, "GET", "/api/talk").await.json().as_array().unwrap().is_empty() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "the line goes with the sound");
    assert!((147..=152).contains(&rig.speaker.received().len()), "{}", rig.speaker.received().len());
    let frames = rig.speaker.received();
    let seconds = (frames.last().unwrap().pts - frames.first().unwrap().pts + 160) as f64 / 8000.0;
    assert!((seconds - 3.0).abs() <= 0.09, "3 s of sound, +-3 %: {seconds}");
    let pcm: Vec<i16> =
        frames.iter().flat_map(|f| f.payload.iter().map(|b| oxrtc_audio::g711::decode_alaw(*b))).collect();
    let (at, off) = (power(&pcm, 440.0), power(&pcm, 1000.0));
    assert!(at > 50.0 * off.max(1.0), "the tone is there: {at} against {off}");
    assert!(frames.windows(2).all(|w| w[1].pts - w[0].pts == 160), "every 20 ms, in order");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_policy_and_the_stop_hold_on_the_real_player() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg not found") };
    let dir = temp_dir("talk-real-policy");
    tone(&tools, &dir.join("beep.wav"), 440, 3);
    // No directory named: a local path is refused naming the key.
    let closed = rig(&tools, Vec::new()).await;
    let refused = call(&closed, "POST", "/api/ffmpeg?dst=cam&file=beep.wav").await;
    assert_eq!(refused.status, 403, "{}", refused.text());
    assert!(refused.text().contains("talk.media_dirs"), "{}", refused.text());
    assert_eq!(closed.speaker.opens(), 0, "a refused file opens no session at the camera");

    let rig = rig(&tools, vec![dir.clone()]).await;
    for target in ["file=../beep.wav", "file=missing.wav", "file=concat:a|b", "file=lavfi", "live=file:///etc/passwd"] {
        let reply = call(&rig, "POST", &format!("/api/ffmpeg?dst=cam&{target}")).await;
        assert!((400..500).contains(&reply.status), "{target}: {} {}", reply.status, reply.text());
    }
    assert_eq!(rig.speaker.opens(), 0);

    // A loop plays until it is stopped; nothing arrives after the stop.
    assert_eq!(call(&rig, "POST", "/api/ffmpeg?dst=cam&file=beep.wav&loop=1&duration=30").await.status, 200);
    assert!(wait(Duration::from_secs(6), || rig.speaker.received().len() >= 20).await);
    assert_eq!(call(&rig, "DELETE", "/api/talk?dst=cam").await.status, 200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let seen = rig.speaker.received().len();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(rig.speaker.received().len(), seen, "no packet after the stop");
    assert_eq!(call(&rig, "GET", "/api/talk").await.json().as_array().unwrap().len(), 0);
}
