//! The tunnels against the reference servers: MediaMTX 1.21.3 serves both on
//! its RTSP port, go2rtc 1.9.15 speaks the WebSocket one as a client (and has
//! no server side, so the tunnel front stands in for a camera that has one).
//! The go2rtc ones skip themselves when it is missing, and fail where
//! `OXRTC_NO_SKIP` is set (`OXRTC_GO2RTC`, `OXRTC_FFMPEG`); the MediaMTX one is `#[ignore]`d, as
//! `rtsp-tunnel`'s: CI has none (`OXRTC_MEDIAMTX`).
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::time::Duration;

use common::camera::demand;
use common::front::{Auth, TunnelFront, header};
use common::peers::{Go2rtc, MediaMtx};
use oxrtc_core::{Codec, MediaKind};

const H264: &str = "  h264: \"ffmpeg:virtual?video=testsrc&size=720#video=h264\"\n";

/// Plays `source` until two pictures have come, and says what it announced.
async fn plays(source: &str) {
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[source.to_owned()]).unwrap();
    let viewer = demand(&stream);
    common::wait_state(&stream, Duration::from_secs(40), |_| stream.snapshot().sources[0].frames >= 2).await;
    let tracks = stream.snapshot().sources[0].tracks.clone();
    viewer.abort();
    assert_eq!((tracks[0].kind, tracks[0].codec), (MediaKind::Video, Codec::H264), "{tracks:?}");
}

/// MediaMTX answers both tunnels on its RTSP port (measured 2026-12-01, and again here).
/// CI has no MediaMTX: run with `OXRTC_MEDIAMTX=<binary> cargo test -p oxrtc-rtsp-client --test peers -- --ignored`.
#[tokio::test]
#[ignore = "needs OXRTC_MEDIAMTX"]
async fn mediamtx_serves_both_tunnels_and_both_play() {
    let Some(mediamtx) = MediaMtx::start().await else { return };
    for scheme in ["rtsp+ws", "rtsp+http"] {
        plays(&format!("{scheme}://127.0.0.1:{}/cam#timeout=30", mediamtx.rtsp)).await;
    }
}

/// A WebSocket front forwarding to a real RTSP server (go2rtc's), read as go2rtc's
/// `#transport=ws://` and as MediaMTX's `rtsp+ws://`.
#[tokio::test]
async fn a_websocket_front_to_go2rtc_plays_in_both_dialects() {
    let Some(go2rtc) = Go2rtc::start(&format!("{H264}")).await else { return };
    let front = TunnelFront::start(go2rtc.rtsp, Auth::None, None).await;
    plays(&format!("rtsp://127.0.0.1:{}/h264#transport=ws://127.0.0.1:{}/ws#timeout=30", go2rtc.rtsp, front.port))
        .await;
    plays(&format!("rtsp+ws://127.0.0.1:{}/h264#timeout=30", front.port)).await;
    plays(&format!("rtsp+http://127.0.0.1:{}/h264#timeout=30", front.port)).await;
}

/// go2rtc's own client, `#transport=ws://`, pulls through the front: the reference
/// of what the handshake must be, with and without the front's own login.
#[tokio::test]
async fn go2rtcs_own_websocket_client_is_served_by_the_front() {
    let Some(camera) = Go2rtc::start(H264).await else { return };
    for (auth, userinfo) in [
        (Auth::None, ""),
        (Auth::Digest { user: "tun".into(), pass: "nel".into() }, "tun:nel@"),
        (Auth::Basic { user: "tun".into(), pass: "nel".into() }, "tun:nel@"),
    ] {
        let front = TunnelFront::start(camera.rtsp, auth.clone(), None).await;
        let puller = format!(
            "  tun: \"rtsp://127.0.0.1:{}/h264#transport=ws://{userinfo}127.0.0.1:{}/rtsp-over-websocket\"\n",
            camera.rtsp, front.port
        );
        let Some(go2rtc) = Go2rtc::start(&puller).await else { return };
        plays(&format!("rtsp://127.0.0.1:{}/tun#timeout=30", go2rtc.rtsp)).await;
        let heads = front.heads();
        eprintln!(
            "go2rtc's requests ({}): {:?}",
            userinfo.is_empty(),
            heads
                .iter()
                .map(|h| (
                    h.lines().next().unwrap().to_owned(),
                    header(h, "Authorization").map(|a| a.split(' ').next().unwrap().to_owned()),
                    header(h, "Sec-WebSocket-Protocol").map(str::to_owned)
                ))
                .collect::<Vec<_>>()
        );
        assert_eq!(header(&heads[0], "Sec-WebSocket-Protocol"), Some("binary"), "{heads:?}");
    }
}
