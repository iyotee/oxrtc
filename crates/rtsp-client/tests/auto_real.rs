//! F13C3 on the real path: an `auto` source against the reference servers.
//!
//! * MediaMTX 1.21.3 with `rtspTransports: [tcp]` answers 461 to a UDP SETUP;
//! * go2rtc 1.9.15 does too (its RTSP server takes only RTP/AVP/TCP);
//! * MediaMTX serving UDP behind a proxy that rewrites the SETUP's
//!   `client_port` to a port nobody reads: the RTSP connection works and the
//!   datagrams go nowhere, a network that drops UDP.
//!
//! Skipped when a program is absent (a failure where `OXRTC_NO_SKIP` is set, as
//! in CI); MediaMTX is `OXRTC_MEDIAMTX`, go2rtc `OXRTC_GO2RTC`, FFmpeg
//! `OXRTC_FFMPEG`.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use common::real::{DEFAULT_FFMPEG, DEFAULT_MEDIAMTX, Scratch, mediamtx_with_pattern, program, read_frames};
use oxrtc_core::SourceDetail;
use oxrtc_rtsp_client::{RtspClientConfig, UdpSettings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;

fn config(silence_ms: u32, grace_ms: u32) -> RtspClientConfig {
    RtspClientConfig {
        udp: UdpSettings { silence_ms, grace_ms, ..UdpSettings::default() },
        ..RtspClientConfig::default()
    }
}

/// Reads 50 frames of `url` and returns the seconds to the first, and the
/// source's detail.
async fn read(url: &str, config: RtspClientConfig) -> (Duration, SourceDetail) {
    let hub = common::hub_with(config);
    let started = tokio::time::Instant::now();
    let stream = hub.upsert("cam", &[url.to_owned()]).unwrap();
    // The first frame, then the rest.
    let first = read_frames(&stream, 1, Duration::from_secs(30)).await;
    let first_after = started.elapsed();
    assert_eq!(first.len(), 1);
    let more = read_frames(&stream, 50, Duration::from_secs(30)).await;
    assert_eq!(more.len(), 50);
    let detail = stream.snapshot().sources[0].detail.clone().expect("a playing source has a detail");
    std::mem::forget(hub);
    (first_after, detail)
}

#[tokio::test]
async fn mediamtx_with_only_tcp_answers_461_and_the_source_reads_tcp_at_once() {
    let (Some(mediamtx), Some(ffmpeg)) =
        (program("OXRTC_MEDIAMTX", DEFAULT_MEDIAMTX), program("OXRTC_FFMPEG", DEFAULT_FFMPEG))
    else {
        return;
    };
    let server = mediamtx_with_pattern(&mediamtx, &ffmpeg, "[tcp]", "auto-tcp").await;
    let (first, detail) =
        read(&format!("rtsp://127.0.0.1:{}/cam#transport=auto", server.port), config(3000, 750)).await;
    eprintln!("MEASURE auto against MediaMTX [tcp]: first frame {first:?}");
    assert_eq!((detail.transport.as_deref(), detail.protocol.as_deref()), (Some("tcp"), Some("rtsp+tcp")));
    assert_eq!(detail.fallback.as_deref(), Some("udp: the camera answered 461 to SETUP"));
    // A round trip after the 461, not the silence of the all-UDP case.
    assert!(first < Duration::from_millis(2500), "first frame after {first:?}");
}

/// go2rtc's directory and process, ended with the test.
struct Go2rtc {
    _child: tokio::process::Child,
    _scratch: Scratch,
    port: u16,
}

async fn go2rtc() -> Option<Go2rtc> {
    let bin = std::env::var_os("OXRTC_GO2RTC").map_or_else(|| common::on_path("go2rtc"), PathBuf::from);
    let ffmpeg = std::env::var("OXRTC_FFMPEG").unwrap_or_else(|_| DEFAULT_FFMPEG.into());
    for program in [bin.as_path(), std::path::Path::new(&ffmpeg)] {
        if !program.is_file() {
            common::skip(&format!("{} not found (set OXRTC_GO2RTC / OXRTC_FFMPEG)", program.display()));
            return None;
        }
    }
    let scratch = Scratch::new("auto-go2rtc");
    let [api, rtsp, webrtc, srtp] = [(); 4].map(|()| common::free_port());
    let config = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\nsrtp:\n  listen: \"127.0.0.1:{srtp}\"\n\
         ffmpeg:\n  bin: \"{ffmpeg}\"\nstreams:\n  h264: \"ffmpeg:virtual?video=testsrc&size=720#video=h264\"\n"
    );
    let path = scratch.0.join("go2rtc.yaml");
    std::fs::write(&path, config).unwrap();
    let child = Command::new(&bin)
        .arg("-config")
        .arg(&path)
        .current_dir(&scratch.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", rtsp)).await.is_err() {
        assert!(tokio::time::Instant::now() < deadline, "go2rtc did not listen on {rtsp}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Some(Go2rtc { _child: child, _scratch: scratch, port: rtsp })
}

#[tokio::test]
async fn go2rtc_as_the_camera_is_read_over_tcp_at_once() {
    let Some(camera) = go2rtc().await else { return };
    let (first, detail) =
        read(&format!("rtsp://127.0.0.1:{}/h264#transport=auto", camera.port), config(3000, 750)).await;
    eprintln!("MEASURE auto against go2rtc: first frame {first:?}");
    assert_eq!(detail.transport.as_deref(), Some("tcp"));
    assert_eq!(detail.fallback.as_deref(), Some("udp: the camera answered 461 to SETUP"));
}

/// A TCP proxy to `target` that rewrites the SETUP's `client_port` to `dead`
/// (a port nobody reads) and the server's own port in what it answers to the
/// proxy's: the RTSP session is whole, and the camera's datagrams go to a
/// port that does not exist. Returns the proxy's port.
async fn blackhole(target: u16, dead: u16) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let Ok(server) = TcpStream::connect(("127.0.0.1", target)).await else { continue };
            let (mut client_read, mut client_write) = client.into_split();
            let (mut server_read, mut server_write) = server.into_split();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                while let Ok(n) = client_read.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    // Only a SETUP is rewritten: the rest (an interleaved
                    // receiver report) is binary.
                    let text = if buf[..n].starts_with(b"SETUP ") {
                        rewrite_client_port(&String::from_utf8_lossy(&buf[..n]), dead).into_bytes()
                    } else {
                        buf[..n].to_vec()
                    };
                    if server_write.write_all(&text).await.is_err() {
                        break;
                    }
                }
            });
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                while let Ok(n) = server_read.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    // Only the head of an RTSP answer names the server's port;
                    // what follows it may be interleaved media, which is binary.
                    let mut text = buf[..n].to_vec();
                    if text.starts_with(b"RTSP/1.0")
                        && let Some(end) = text.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        let head =
                            String::from_utf8_lossy(&text[..end]).replace(&format!(":{target}"), &format!(":{port}"));
                        text.splice(..end, head.into_bytes());
                    }
                    if client_write.write_all(&text).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    (port, task)
}

fn rewrite_client_port(request: &str, dead: u16) -> String {
    let Some(at) = request.find("client_port=") else { return request.to_owned() };
    let from = at + "client_port=".len();
    let len = request[from..].find([';', '\r', '\n']).unwrap_or(request.len() - from);
    format!("{}{dead}-{}{}", &request[..from], dead + 1, &request[from + len..])
}

#[test]
fn the_proxy_rewrites_only_the_client_port() {
    let setup = "SETUP rtsp://h/cam/trackID=0 RTSP/1.0\r\nTransport: RTP/AVP;unicast;client_port=40000-40001\r\n\r\n";
    assert_eq!(
        rewrite_client_port(setup, 9000),
        "SETUP rtsp://h/cam/trackID=0 RTSP/1.0\r\nTransport: RTP/AVP;unicast;client_port=9000-9001\r\n\r\n"
    );
    assert_eq!(rewrite_client_port("PLAY x RTSP/1.0\r\n\r\n", 9000), "PLAY x RTSP/1.0\r\n\r\n");
}

#[tokio::test]
async fn a_network_that_drops_udp_switches_inside_the_bound_and_the_stream_continues() {
    let (Some(mediamtx), Some(ffmpeg)) =
        (program("OXRTC_MEDIAMTX", DEFAULT_MEDIAMTX), program("OXRTC_FFMPEG", DEFAULT_FFMPEG))
    else {
        return;
    };
    let server = mediamtx_with_pattern(&mediamtx, &ffmpeg, "[udp, tcp]", "auto-hole").await;
    // A port nobody listens on, for TCP and UDP both.
    let (dead_rtp, dead_rtcp) = common::udp_camera::udp_pair().await;
    let dead = dead_rtp.local_addr().unwrap().port();
    drop((dead_rtp, dead_rtcp));
    let (proxy, _task) = blackhole(server.port, dead).await;
    let url = format!("rtsp://127.0.0.1:{proxy}/cam#transport=auto");
    // The silence MediaMTX waits (3 s) and a grace of half a second.
    let (first, detail) = read(&url, config(3000, 500)).await;
    eprintln!("MEASURE auto behind a UDP black hole (grace 500 ms, silence 3000 ms): first frame {first:?}");
    assert_eq!(detail.transport.as_deref(), Some("tcp"), "{detail:?}");
    assert!(detail.fallback.as_deref().is_some_and(|f| f.starts_with("udp: no packet in ")), "{:?}", detail.fallback);
    // Before the silence of the bound was over (the MediaMTX client, on the
    // same path, shows its picture after 3 s and a handshake).
    assert!(first < Duration::from_millis(3000), "first frame after {first:?}");
    // The log of MediaMTX says the second session (TCP) was served.
    let log = std::fs::read_to_string(server.scratch.0.join("mediamtx.log")).unwrap_or_default();
    assert!(log.contains("with TCP"), "{log}");
}
