//! The Transport negotiation with the clients that matter, on the real path:
//! FFmpeg offering UDP first, then go2rtc 1.9.15 and MediaMTX 1.21.3 pulling a
//! stream of this server as their RTSP source (D78). Each program is skipped,
//! loudly, where it is absent (CI sets OXRTC_NO_SKIP).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use common::tools::{copied_frames, encode, ffmpeg, run, skip, try_copied_frames};
use common::{Clip, Factory, config, hub, start};
use oxrtc_core::{Codec, Hub};
use tokio::process::{Child, Command};

const DEFAULT_GO2RTC: &str = "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe";
const DEFAULT_MEDIAMTX: &str = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe";

/// What a three-second copy through a relay must hold: 75 pictures of the 25
/// fps clip, less at most its one second between keyframes, which FFmpeg
/// discards when the relay hands it the stream in the middle of it (measured
/// through go2rtc 1.9.15: 76 pictures, or 52 to 57).
const RELAYED_FRAMES: u64 = 50;

/// A hub with stream "cam": four seconds of encoded test pattern, replayed.
async fn clip_hub() -> Option<Arc<Hub>> {
    let ffmpeg = ffmpeg()?;
    let clip = Clip::from_annex_b(Codec::H264, &encode(&ffmpeg, Codec::H264, 4).await);
    let factory = Arc::new(Factory::default());
    factory.clip("cam", clip);
    let hub = hub(factory);
    hub.upsert("cam", &["clip:cam"]).unwrap();
    Some(hub)
}

/// A TCP port that was free a moment ago.
fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

fn binary(var: &str, default: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var(var).unwrap_or_else(|_| default.to_owned()));
    if path.is_file() {
        Some(path)
    } else {
        skip(&format!("{} not found (set {var})", path.display()));
        None
    }
}

/// A reference server running on a configuration of the test's, killed when dropped.
struct Reference {
    child: Child,
    _dir: tempfile::TempDir,
    rtsp_port: u16,
}

impl Reference {
    async fn start(
        program: &Path,
        args: impl FnOnce(&Path) -> Vec<String>,
        name: &str,
        text: &str,
        rtsp_port: u16,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(name);
        std::fs::write(&config, text).unwrap();
        let child = Command::new(program)
            .args(args(&config))
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let me = Self { child, _dir: dir, rtsp_port };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while tokio::net::TcpStream::connect(("127.0.0.1", rtsp_port)).await.is_err() {
            assert!(tokio::time::Instant::now() < deadline, "the reference did not listen on {rtsp_port}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        me
    }

    fn url(&self, path: &str) -> String {
        format!("rtsp://127.0.0.1:{}/{path}", self.rtsp_port)
    }
}

impl Drop for Reference {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_that_offers_udp_alone_is_refused_and_its_default_order_reads_over_tcp() {
    let Some(hub) = clip_hub().await else { return };
    let server = start(hub, config()).await;
    let ffmpeg = ffmpeg().unwrap();
    let url = server.url("cam?video");
    let (ok, _, errors) = run(
        &ffmpeg,
        &["-hide_banner", "-nostats", "-rtsp_transport", "udp", "-i", &url, "-t", "2", "-f", "null", "-"],
        Duration::from_secs(30),
    )
    .await;
    assert!(!ok, "FFmpeg read over UDP, which this server does not run");
    assert!(errors.contains("461"), "FFmpeg was not answered 461: {errors}");
    // Its default order: UDP, refused, then TCP.
    let (frames, errors) = copied_frames(&url, None, 3).await;
    assert!(frames >= 60, "only {frames} frames: {errors}");
    assert!(errors.contains("461"), "UDP was not tried first: {errors}");
}

#[tokio::test(flavor = "multi_thread")]
async fn go2rtc_pulls_a_stream_of_this_server() {
    let Some(go2rtc) = binary("OXRTC_GO2RTC", DEFAULT_GO2RTC) else { return };
    let Some(hub) = clip_hub().await else { return };
    let server = start(hub.clone(), config()).await;
    let [api, rtsp, webrtc, srtp] = [(); 4].map(|()| free_port());
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\nsrtp:\n  listen: \"127.0.0.1:{srtp}\"\n\
         streams:\n  cam: \"{}#timeout=10\"\n",
        server.url("cam")
    );
    let go2rtc =
        Reference::start(&go2rtc, |c| vec!["-config".into(), c.display().to_string()], "go2rtc.yaml", &text, rtsp)
            .await;
    // go2rtc connects to its source when the first reader comes (the first
    // seconds are its start, not what it relays) and leaves it with the last
    // one: who reads this server is asked while go2rtc's reader still plays.
    let (mut frames, mut errors, mut ours) = (0, String::new(), false);
    for _ in 0..5 {
        let url = go2rtc.url("cam");
        let reading = tokio::spawn(async move { try_copied_frames(&url, Some("tcp"), 3).await });
        while !reading.is_finished() {
            ours |= is_read_over_rtsp(&hub);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // A refusal is a relay whose source has not connected yet: ask again.
        (frames, errors) = reading.await.unwrap().unwrap_or_else(|refused| (0, refused));
        if frames >= RELAYED_FRAMES {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(frames >= RELAYED_FRAMES, "only {frames} frames through go2rtc: {errors}");
    assert!(ours, "go2rtc was never an RTSP consumer of the stream");
}

fn is_read_over_rtsp(hub: &Hub) -> bool {
    hub.get("cam").unwrap().snapshot().consumers.iter().any(|c| c.kind == "rtsp")
}

async fn mediamtx_pulls(transport: &str) {
    let Some(mediamtx) = binary("OXRTC_MEDIAMTX", DEFAULT_MEDIAMTX) else { return };
    let Some(hub) = clip_hub().await else { return };
    let server = start(hub.clone(), config()).await;
    let rtsp = free_port();
    // JSON is YAML: every listener MediaMTX has but RTSP is off, so that it
    // binds nothing another test, or another lane, holds.
    let text = format!(
        r#"{{"logLevel": "info", "api": false, "metrics": false, "pprof": false, "playback": false, "rtmp": false,
        "hls": false, "srt": false, "moq": false, "webrtc": false, "rtsp": true, "rtspTransports": ["tcp"],
        "rtspEncryption": "no", "rtspAddress": "127.0.0.1:{rtsp}", "authMethod": "internal",
        "authInternalUsers": [{{"user": "any", "pass": "", "ips": ["127.0.0.1/32"],
        "permissions": [{{"action": "publish"}}, {{"action": "read"}}]}}],
        "paths": {{"cam": {{"source": "{}", "sourceOnDemand": false, "rtspTransport": "{transport}"}}}}}}"#,
        server.url("cam")
    );
    let mediamtx = Reference::start(&mediamtx, |c| vec![c.display().to_string()], "mediamtx.yml", &text, rtsp).await;
    // The path is ready once its source is: give it the time a camera takes.
    let mut frames = 0;
    let mut errors = String::new();
    for _ in 0..5 {
        // A `404` is a path whose source has not connected yet: ask again.
        (frames, errors) =
            try_copied_frames(&mediamtx.url("cam"), Some("tcp"), 3).await.unwrap_or_else(|refused| (0, refused));
        if frames >= RELAYED_FRAMES {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(frames >= RELAYED_FRAMES, "only {frames} frames through MediaMTX ({transport}): {errors}");
    // `sourceOnDemand: false`: MediaMTX keeps its source with no reader left.
    assert!(is_read_over_rtsp(&hub), "MediaMTX is no RTSP consumer of the stream ({transport})");
}

#[tokio::test(flavor = "multi_thread")]
async fn mediamtx_pulls_a_stream_of_this_server_over_tcp() {
    mediamtx_pulls("tcp").await;
}

/// MediaMTX's default: UDP first, and TCP when the server refuses it.
#[tokio::test(flavor = "multi_thread")]
async fn mediamtx_that_tries_udp_first_falls_back_to_tcp() {
    mediamtx_pulls("automatic").await;
}
