//! Helpers shared by the integration tests.
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

pub mod relay;
pub mod ts;

use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{ConsumerTag, Drivers, Event, Hub, Limits, Stream, Subscription, Want};
use oxrtc_net::ListenerRegistry;
use oxrtc_rawnet::RawnetFactory;

const DEFAULT_FFMPEG: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin/ffmpeg.exe";

/// Says why a test skips itself (a program it needs is not on this machine),
/// and fails it instead where `OXRTC_NO_SKIP` is set, as CI sets it.
pub fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}

/// FFmpeg: `OXRTC_FFMPEG`, else the one on `PATH`, else the Windows install.
pub fn ffmpeg() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("OXRTC_FFMPEG").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(path);
    }
    let exe = format!("ffmpeg{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(&exe))
        .find(|p| p.is_file())
        .or_else(|| Some(PathBuf::from(DEFAULT_FFMPEG)).filter(|p| p.is_file()))
}

/// A UDP port nothing holds on 127.0.0.1. It is let go before it is used, so it comes from below the ports
/// the system hands out by itself (Linux from 32768, Windows from 49152), where a neighbour's `:0` would take
/// it in between; each process starts at its own place, and never gives the same one twice. Always even: an RTP
/// sender's RTCP goes to the port after the one it is given.
pub fn free_udp_port() -> u16 {
    const PAIRS: u32 = 6000;
    static DRAWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let start = std::process::id().wrapping_mul(97);
    for _ in 0..PAIRS {
        let draw = DRAWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let port = 20_000 + u16::try_from(start.wrapping_add(draw) % PAIRS).unwrap() * 2;
        if UdpSocket::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free UDP port between 20000 and 32000");
}

/// A hub with the listening sources, quick retries and a short idle grace.
pub fn hub(max_listeners: usize) -> Arc<Hub> {
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(RawnetFactory::new(ListenerRegistry::new(max_listeners), 4096)));
    Hub::new(
        drivers,
        Limits {
            probe_timeout: Duration::from_secs(20),
            connect_timeout: Duration::from_secs(20),
            stall_timeout: Duration::from_secs(20),
            idle_grace: Duration::from_millis(100),
            backoff_initial: Duration::from_millis(200),
            backoff_max: Duration::from_secs(1),
            ..Limits::default()
        },
    )
}

pub async fn subscribe(stream: &Arc<Stream>, want: &Want) -> Subscription {
    tokio::time::timeout(Duration::from_secs(30), stream.subscribe(want, ConsumerTag::new("test")))
        .await
        .expect("subscribe timed out")
        .expect("subscribe failed")
}

pub async fn next(sub: &mut Subscription) -> Event {
    tokio::time::timeout(Duration::from_secs(20), sub.recv()).await.expect("no event within 20 s").expect("closed")
}

/// The arguments of FFmpeg pushing a test pattern as H.264 to `video_port` and
/// a tone as Opus to `audio_port` (both on 127.0.0.1), for `seconds`, in real
/// time. `sdp`, when given, is the file FFmpeg writes its SDP to.
///
/// The ports it sends FROM are given too: left alone it takes any port and wants the next one for RTCP,
/// and where the system hands ports out one after the other (Windows) a neighbour test has that one.
pub fn push_args(
    video_port: u16,
    audio_port: u16,
    seconds: u32,
    in_band_headers: bool,
    sdp: Option<&std::path::Path>,
) -> Vec<String> {
    // `-t` is an input option here: after the last output FFmpeg ignores it.
    let secs = seconds.to_string();
    let mut args: Vec<String> = "-hide_banner -loglevel error -nostdin -re".split(' ').map(str::to_owned).collect();
    // A global option: one file for the SDP of every RTP output.
    if let Some(sdp) = sdp {
        args.extend(["-sdp_file".into(), sdp.display().to_string()]);
    }
    for input in ["testsrc2=size=320x240:rate=15", "sine=frequency=440:sample_rate=48000"] {
        args.extend(["-t".into(), secs.clone(), "-f".into(), "lavfi".into(), "-i".into(), input.into()]);
    }
    let mut video = "-map 0:v -c:v libx264 -preset ultrafast -tune zerolatency -g 15 -bf 0 -pix_fmt yuv420p".to_owned();
    if in_band_headers {
        video.push_str(" -x264-params repeat-headers=1");
    }
    args.extend(video.split(' ').map(str::to_owned));
    args.extend(["-payload_type".into(), "96".into()]);
    let from = || format!("localrtpport={}&localrtcpport={}", free_udp_port(), free_udp_port());
    args.extend(["-f".into(), "rtp".into(), format!("rtp://127.0.0.1:{video_port}?pkt_size=1200&{}", from())]);
    args.extend("-map 1:a -c:a libopus -ar 48000 -ac 2 -b:a 64k -payload_type 97".split(' ').map(str::to_owned));
    args.extend(["-f".into(), "rtp".into(), format!("rtp://127.0.0.1:{audio_port}?{}", from())]);
    args
}

/// A directory of its own, removed with the guard.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        loop {
            let draw = DRAWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("oxrtc-rawnet-{tag}-{}-{draw}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("cannot create {}: {e}", dir.display()),
            }
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The SDP FFmpeg writes for the two outputs of [`push_args`]: a short run
/// against sockets held open (a closed port would answer ICMP).
pub async fn probe_sdp(ffmpeg: &std::path::Path) -> String {
    let dir = TempDir::new("sdp");
    let sink_video = UdpSocket::bind("127.0.0.1:0").unwrap();
    let sink_audio = UdpSocket::bind("127.0.0.1:0").unwrap();
    let file = dir.0.join("push.sdp");
    let args = push_args(
        sink_video.local_addr().unwrap().port(),
        sink_audio.local_addr().unwrap().port(),
        1,
        false,
        Some(&file),
    );
    let status = tokio::time::timeout(
        Duration::from_secs(30),
        tokio::process::Command::new(ffmpeg).args(&args).kill_on_drop(true).status(),
    )
    .await
    .expect("ffmpeg did not end")
    .unwrap();
    assert!(status.success(), "ffmpeg failed to write its SDP");
    std::fs::read_to_string(&file).unwrap()
}
