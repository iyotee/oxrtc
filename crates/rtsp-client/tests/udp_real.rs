//! F13C2 on the real path: the client reads UDP from MediaMTX 1.21.3 (gortsplib's
//! server), and what it reads over UDP is what it reads over TCP, frame for
//! frame. (FFmpeg 8.0.1 cannot be a second camera: `-rtsp_flags listen` only
//! receives a publication, it never serves a reader.) Skipped when a program is
//! absent (a failure where `OXRTC_NO_SKIP` is set, as in CI); MediaMTX is
//! `OXRTC_MEDIAMTX`, FFmpeg `OXRTC_FFMPEG`.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use common::real::{DEFAULT_FFMPEG, DEFAULT_MEDIAMTX, Scratch, program, read_frames, spawn, test_pattern};
use common::udp_camera::udp_pair;
use oxrtc_rtsp_client::RtspClientConfig;

#[tokio::test]
async fn mediamtx_serves_udp_and_the_frames_equal_those_read_over_tcp() {
    let (Some(mediamtx), Some(ffmpeg)) =
        (program("OXRTC_MEDIAMTX", DEFAULT_MEDIAMTX), program("OXRTC_FFMPEG", DEFAULT_FFMPEG))
    else {
        return;
    };
    let scratch = Scratch::new("mtx");
    let tcp = common::free_port();
    let (rtp, rtcp) = udp_pair().await;
    let (rtp_port, rtcp_port) = (rtp.local_addr().unwrap().port(), rtcp.local_addr().unwrap().port());
    drop((rtp, rtcp));
    let config = format!(
        "logLevel: info\napi: no\nmetrics: no\npprof: no\nplayback: no\nrtmp: no\nhls: no\nwebrtc: no\nsrt: no\nmoq: no\n\
         rtsp: yes\nrtspTransports: [udp, tcp]\nrtspAddress: 127.0.0.1:{tcp}\nrtpAddress: 127.0.0.1:{rtp_port}\n\
         rtcpAddress: 127.0.0.1:{rtcp_port}\npaths:\n  cam:\n"
    );
    std::fs::write(scratch.0.join("mediamtx.yml"), config).unwrap();
    let _server = spawn(&mediamtx, &["mediamtx.yml".into()], &scratch.0, "mediamtx.log");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut args: Vec<String> = vec!["-v".into(), "error".into()];
    args.extend(test_pattern());
    args.extend(["-f", "rtsp", "-rtsp_transport", "tcp", &format!("rtsp://127.0.0.1:{tcp}/cam")].map(str::to_owned));
    let _camera = spawn(&ffmpeg, &args, &scratch.0, "ffmpeg.log");
    tokio::time::sleep(Duration::from_secs(3)).await;

    let hub = common::hub_with(RtspClientConfig::default());
    let by_tcp = hub.upsert("by_tcp", &[format!("rtsp://127.0.0.1:{tcp}/cam#transport=tcp")]).unwrap();
    let tcp_reader = {
        let stream = by_tcp.clone();
        tokio::spawn(async move { read_frames(&stream, 200, Duration::from_secs(30)).await })
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    let by_udp = hub.upsert("by_udp", &[format!("rtsp://127.0.0.1:{tcp}/cam#transport=udp")]).unwrap();
    let udp_frames = read_frames(&by_udp, 100, Duration::from_secs(30)).await;
    let detail = by_udp.snapshot().sources[0].detail.clone().unwrap();
    let tcp_frames = tcp_reader.await.unwrap();

    assert_eq!((detail.transport.as_deref(), detail.protocol.as_deref()), (Some("udp"), Some("rtsp+udp")));
    assert_eq!(detail.lost, 0, "loopback loses nothing: {detail:?}");
    // Both read the same live publication: a frame read over UDP is, byte for
    // byte, one read over TCP (the two start at different moments, so the
    // first of each may be one the other never saw).
    let seen: BTreeSet<&Vec<u8>> = tcp_frames.iter().collect();
    let shared = udp_frames.iter().filter(|f| seen.contains(f)).count();
    assert!(
        shared + 3 >= udp_frames.len(),
        "{shared} of {} frames read over UDP were read over TCP too",
        udp_frames.len()
    );
    // MediaMTX itself says which transport its reader took.
    let log = std::fs::read_to_string(scratch.0.join("mediamtx.log")).unwrap_or_default();
    assert!(log.contains("with UDP"), "MediaMTX did not serve UDP: {log}");
}
