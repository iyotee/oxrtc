//! The driver against a real RTSP server: go2rtc serving FFmpeg's test
//! pattern, on free ports, with RTSP authentication on. Skipped when go2rtc or
//! FFmpeg is absent (a failure where `OXRTC_NO_SKIP` is set, as in CI);
//! go2rtc is `OXRTC_GO2RTC`, else the one on `PATH`, and FFmpeg `OXRTC_FFMPEG`.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::frame::{NalUnits, h264_is_keyframe, h264_nal_type, h265_is_keyframe, h265_nal_type, validate_avcc};
use oxrtc_core::{Codec, CodecParams, ConsumerTag, Event, MediaKind, Stream, Subscription, TrackInfo, Want};
use tokio::process::{Child, Command};

const DEFAULT_FFMPEG: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe";

/// A directory of its own for one go2rtc: named after the process and a count
/// of its draws, and created with `create_dir`, which refuses a name that
/// exists. Named after the clock, the tests of this file, which run at once,
/// could be given one directory in the same tick and each overwrite the other's
/// `go2rtc.yaml` (as the end-to-end harness's cameras did in the Windows job
/// of 52e3474).
fn fresh_dir() -> PathBuf {
    static DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    loop {
        let draw = DRAWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("oxrtc-rtsp-client-{}-{draw}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("cannot create {}: {e}", dir.display()),
        }
    }
}

#[test]
fn a_directory_that_exists_is_never_given_again() {
    let first = fresh_dir();
    let draws: Vec<PathBuf> = (0..50).map(|_| fresh_dir()).collect();
    let distinct: std::collections::BTreeSet<_> = draws.iter().chain([&first]).collect();
    for dir in &distinct {
        let _ = std::fs::remove_dir_all(dir);
    }
    assert_eq!(distinct.len(), draws.len() + 1);
}

struct Go2rtc {
    child: Child,
    dir: PathBuf,
    rtsp_port: u16,
}

impl Drop for Go2rtc {
    fn drop(&mut self) {
        // Our own child, through its handle; kill_on_drop is the backstop.
        let _ = self.child.start_kill();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Go2rtc {
    /// Kills go2rtc, waits for it to exit, then removes its directory (retried:
    /// the FFmpeg go2rtc started keeps it as working directory until it notices
    /// its output is gone, a moment later).
    async fn stop(mut self) {
        let _ = self.child.kill().await;
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.dir).is_ok() || !self.dir.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        eprintln!("could not remove {}", self.dir.display());
    }

    async fn start() -> Option<Self> {
        Self::start_with(false).await
    }

    /// `with_sound`: the stream `sound` is a file of H.264 and A-law, made
    /// with FFmpeg, so that the camera has both kinds of media.
    async fn start_with(with_sound: bool) -> Option<Self> {
        let go2rtc = std::env::var_os("OXRTC_GO2RTC").map_or_else(|| common::on_path("go2rtc"), PathBuf::from);
        let ffmpeg = std::env::var("OXRTC_FFMPEG").unwrap_or_else(|_| DEFAULT_FFMPEG.into());
        for bin in [go2rtc.as_path(), std::path::Path::new(&ffmpeg)] {
            if !bin.is_file() {
                common::skip(&format!("{} not found (set OXRTC_GO2RTC / OXRTC_FFMPEG)", bin.display()));
                return None;
            }
        }
        let [api, rtsp, webrtc, srtp] = [(); 4].map(|()| common::free_port());
        let dir = fresh_dir();
        if with_sound {
            let made = Command::new(&ffmpeg)
                .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=25"])
                .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=8000", "-t", "120"])
                .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "25", "-c:a", "pcm_alaw", "-ac", "1"])
                .arg("sound.mkv")
                .current_dir(&dir)
                .stdin(Stdio::null())
                .status()
                .await
                .unwrap();
            assert!(made.success(), "ffmpeg could not make the camera's file");
        }
        let config = format!(
            "api:\n  listen: \"127.0.0.1:{api}\"\n\
             rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n  username: \"user\"\n  password: \"p@ss\"\n\
             webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n\
             srtp:\n  listen: \"127.0.0.1:{srtp}\"\n\
             ffmpeg:\n  bin: \"{ffmpeg}\"\n\
             streams:\n\
             \x20 h264: \"ffmpeg:virtual?video=testsrc&size=720#video=h264\"\n\
             \x20 h265: \"ffmpeg:virtual?video=testsrc&size=720#video=h265\"\n\
             \x20 sound: \"ffmpeg:sound.mkv#video=copy#audio=copy\"\n"
        );
        let path = dir.join("go2rtc.yaml");
        std::fs::write(&path, config).unwrap();
        let child = Command::new(&go2rtc)
            .arg("-config")
            .arg(&path)
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let me = Self { child, dir, rtsp_port: rtsp };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::net::TcpStream::connect(("127.0.0.1", rtsp)).await.is_err() {
            assert!(tokio::time::Instant::now() < deadline, "go2rtc did not listen on {rtsp}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Some(me)
    }

    fn url(&self, userinfo: &str, path: &str) -> String {
        self.url_with(userinfo, path, "")
    }

    /// With more fragments of the source after `#timeout=10`.
    fn url_with(&self, userinfo: &str, path: &str, fragments: &str) -> String {
        format!("rtsp://{userinfo}127.0.0.1:{}/{path}#timeout=10{fragments}", self.rtsp_port)
    }
}

async fn subscribe(stream: &Arc<Stream>, want: &Want) -> Subscription {
    tokio::time::timeout(Duration::from_secs(30), stream.subscribe(want, ConsumerTag::new("test")))
        .await
        .expect("subscribe timed out")
        .expect("subscribe failed")
}

async fn next(sub: &mut Subscription) -> Event {
    tokio::time::timeout(Duration::from_secs(20), sub.recv()).await.expect("no event within 20 s").expect("closed")
}

type Check = fn(&[u8]) -> bool;
type NalType = fn(&[u8]) -> Option<u8>;

/// Reads `frames` video frames and checks what the driver promises.
async fn check_video(sub: &mut Subscription, codec: Codec, frames: usize) -> Arc<[TrackInfo]> {
    let Event::Tracks(mut tracks) = next(sub).await else { panic!("first event is not Tracks") };
    assert_eq!((tracks[0].kind, tracks[0].codec), (MediaKind::Video, codec), "{tracks:?}");
    assert_eq!(tracks[0].clock_rate, 90_000);
    let (is_key, nal_type, param_types): (Check, NalType, &[u8]) = match codec {
        Codec::H264 => (h264_is_keyframe, h264_nal_type, &[7, 8]),
        _ => (h265_is_keyframe, h265_nal_type, &[32, 33, 34]),
    };
    let (mut seen, mut keyframes, mut last_pts) = (0, 0, i64::MIN);
    while seen < frames {
        match next(sub).await {
            Event::Tracks(t) => tracks = t,
            Event::Discontinuity => panic!("discontinuity while reading at full speed"),
            Event::Frame { track, frame } => {
                if tracks[track].kind != MediaKind::Video {
                    continue;
                }
                validate_avcc(&frame.data).expect("not AVCC");
                if seen == 0 {
                    assert!(frame.keyframe, "first video frame is not a keyframe");
                }
                if frame.keyframe {
                    keyframes += 1;
                    assert!(is_key(&frame.data), "keyframe without an IRAP/IDR NAL");
                    let types: Vec<u8> = NalUnits::new(&frame.data).filter_map(nal_type).collect();
                    for t in param_types {
                        assert!(types.contains(t), "keyframe lacks parameter set {t}: {types:?}");
                    }
                }
                assert!(frame.pts >= last_pts, "pts went back: {} after {last_pts}", frame.pts);
                last_pts = frame.pts;
                seen += 1;
            }
        }
    }
    assert!(keyframes >= 1);
    tracks
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h264_from_go2rtc_with_credentials_and_an_in_process_relay() {
    let Some(go2rtc) = Go2rtc::start().await else { return };
    // Nothing listens on the relay port: the relay can only work in-process.
    let relay_port = common::free_port();
    let hub = common::hub(vec![relay_port]);
    let camera = hub.upsert("cam", &[go2rtc.url("user:p%40ss@", "h264")]).unwrap();
    let relay = hub.upsert("relay", &[format!("rtsp://127.0.0.1:{relay_port}/cam?video#timeout=20")]).unwrap();

    let mut sub = subscribe(&camera, &Want::all()).await;
    let tracks = check_video(&mut sub, Codec::H264, 60).await;
    assert!(matches!(&tracks[0].params, CodecParams::H264 { sps, pps } if !sps.is_empty() && !pps.is_empty()));

    let mut relayed = subscribe(&relay, &Want::from_query("video").unwrap()).await;
    check_video(&mut relayed, Codec::H264, 10).await;
    let source = &relay.snapshot().sources[0];
    assert!(source.frames >= 10, "{source:?}");

    drop((sub, relayed));
    tokio::time::sleep(Duration::from_millis(500)).await; // TEARDOWN reaches go2rtc, which stops FFmpeg
    go2rtc.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h265_from_go2rtc() {
    let Some(go2rtc) = Go2rtc::start().await else { return };
    let hub = common::hub(vec![]);
    let camera = hub.upsert("cam", &[go2rtc.url("user:p%40ss@", "h265")]).unwrap();
    let mut sub = subscribe(&camera, &Want::from_query("video").unwrap()).await;
    let tracks = check_video(&mut sub, Codec::H265, 30).await;
    assert!(matches!(&tracks[0].params, CodecParams::H265 { vps, .. } if !vps.is_empty()), "{tracks:?}");
    drop(sub);
    tokio::time::sleep(Duration::from_millis(500)).await;
    go2rtc.stop().await;
}

// go2rtc skips RTSP authentication for loopback clients (see docs/DECISIONS.md,
// D7), and tests may only use 127.0.0.1: a wrong password cannot fail here. The
// 401 path is covered against a scripted camera in `fake_camera.rs`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go2rtc_lets_loopback_clients_in_whatever_the_password() {
    let Some(go2rtc) = Go2rtc::start().await else { return };
    let hub = common::hub(vec![]);
    let camera = hub.upsert("cam", &[go2rtc.url("user:wrong@", "h264")]).unwrap();
    let mut sub = subscribe(&camera, &Want::from_query("video").unwrap()).await;
    check_video(&mut sub, Codec::H264, 5).await;
    drop(sub);
    tokio::time::sleep(Duration::from_millis(500)).await;
    go2rtc.stop().await;
}

/// The kinds of the tracks the stream announces once its media flows, and the
/// subscription that keeps the source up.
async fn tracks_of(stream: &Arc<Stream>, want: &Want) -> (Vec<MediaKind>, Subscription) {
    let mut sub = subscribe(stream, want).await;
    let Event::Tracks(tracks) = next(&mut sub).await else { panic!("first event is not Tracks") };
    // Media flows: the packets are counted on the connection.
    let mut frames = 0;
    while frames < 20 {
        if let Event::Frame { .. } = next(&mut sub).await {
            frames += 1;
        }
    }
    (tracks.iter().map(|t| t.kind).collect(), sub)
}

/// `#media=` sets up only the kinds it names, on a camera that has both, and
/// the source says where and how it is connected.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn media_picks_the_kinds_of_a_camera_with_sound() {
    let Some(go2rtc) = Go2rtc::start_with(true).await else { return };
    let hub = common::hub(vec![]);
    let both = hub.upsert("both", &[go2rtc.url("user:p%40ss@", "sound")]).unwrap();
    let (kinds, _held) = tracks_of(&both, &Want::all()).await;
    assert_eq!(kinds, [MediaKind::Video, MediaKind::Audio]);
    let detail = both.snapshot().sources[0].detail.clone().expect("a running source says where it is connected");
    assert_eq!(detail.peer, Some(format!("127.0.0.1:{}", go2rtc.rtsp_port)));
    assert_eq!((detail.protocol.as_deref(), detail.transport.as_deref()), (Some("rtsp+tcp"), Some("tcp")));
    assert!(detail.packets >= 20, "{detail:?}");
    assert_eq!(detail.lost, 0, "{detail:?}");
    // MediaMTX 1.21.3 measures the jitter of a source read over TCP too (672
    // clock units on 90 kHz, measured against this same go2rtc): a figure above
    // zero from real packets, and nowhere near the seconds a clock mix-up gives.
    assert!((1..5_000_000).contains(&detail.jitter_us), "{detail:?}");

    for (fragment, kinds) in [
        ("#media=video", vec![MediaKind::Video]),
        ("#media=audio", vec![MediaKind::Audio]),
        ("#media=video,audio", vec![MediaKind::Video, MediaKind::Audio]),
    ] {
        let name = format!("c{}", fragment.len());
        let stream = hub.upsert(&name, &[go2rtc.url_with("user:p%40ss@", "sound", fragment)]).unwrap();
        assert_eq!(tracks_of(&stream, &Want::all()).await.0, kinds, "{fragment}");
    }
    drop(hub);
    tokio::time::sleep(Duration::from_millis(500)).await;
    go2rtc.stop().await;
}

/// go2rtc files carry `#backchannel=0` for doorbells that choke on the
/// request for a speaker, and `#transport=tcp`: both play, and what the source
/// says of itself does not carry a credential.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn go2rtc_s_own_spellings_play_and_no_credential_is_listed() {
    let Some(go2rtc) = Go2rtc::start().await else { return };
    let hub = common::hub(vec![]);
    let camera = hub
        .upsert("cam", &[go2rtc.url_with("user:p%40ss@", "h264", "#backchannel=0#transport=tcp#media=video")])
        .unwrap();
    let mut sub = subscribe(&camera, &Want::from_query("video").unwrap()).await;
    check_video(&mut sub, Codec::H264, 10).await;
    let source = &camera.snapshot().sources[0];
    let shown = format!("{source:?}");
    assert!(!shown.contains("p@ss") && !shown.contains("p%40ss") && !shown.contains("user:"), "{shown}");
    assert!(source.detail.is_some());
    drop(sub);
    tokio::time::sleep(Duration::from_millis(500)).await;
    go2rtc.stop().await;
}
