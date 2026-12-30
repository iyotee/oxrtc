//! A pull through a network that lets no UDP through (F29 WP4): MediaMTX
//! 1.21.3 and go2rtc 1.9.15 each listening for WebRTC on TCP only, the engine
//! connecting to their ICE-TCP passive candidates, a real FFmpeg camera
//! behind them and FFmpeg `-xerror` decoding what comes out.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::pulled::loopback_config;
use common::pulled::pulled;
use common::refs::{binary, binary_mtx, ffmpeg_camera, free_port, mediamtx, scratch, spawn, wait_tcp};
use common::whep_pull::pull_and_decode;
use common::{ffmpeg_path, skip};
use oxrtc_core::peer::{PeerConnector, PeerMedia};
use oxrtc_core::{CancellationToken, Codec, MediaKind, PeerConfig};
use oxrtc_webrtc::WebRtcClient;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::process::Command;

const MTX: &str = "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe";
const GO2RTC: &str = "K:/LABS/CascadeProjects/bench-bin/go2rtc-1.9.15/go2rtc.exe";

/// Once with the default networks (UDP and TCP: the peer offers no UDP, so TCP
/// is tried at once) and once with `pull_networks: [tcp4]`.
fn configs() -> [PeerConfig; 2] {
    let mut only_tcp = loopback_config();
    only_tcp.address_filters.networks = vec!["tcp4".to_owned()];
    [loopback_config(), only_tcp]
}

async fn pull_over_tcp(port: u16, path: &str) {
    for config in configs() {
        let networks = config.address_filters.networks.clone();
        let (pictures, stats) = pull_and_decode(config, port, path).await;
        assert_eq!(pictures, 60, "{networks:?}");
        assert_eq!(stats.transport.as_deref(), Some("tcp"), "{networks:?} {stats:?}");
    }
}

#[tokio::test]
async fn the_engine_pulls_over_tcp_from_a_mediamtx_that_takes_no_udp() {
    let Some(binary) = binary("OXRTC_MEDIAMTX", MTX) else { return };
    if !ffmpeg_path().exists() {
        return skip("no ffmpeg");
    }
    let [rtsp, http, tcp] = [(); 3].map(|()| free_port());
    let off = ["metrics", "pprof", "playback", "hls", "rtmp", "srt", "moq"].map(|p| format!("{p}: no\n")).concat();
    let config = format!(
        "{off}api: no\nrtspTransports: [tcp]\nrtspAddress: 127.0.0.1:{rtsp}\nwebrtcAddress: 127.0.0.1:{http}\n\
         webrtcLocalUDPAddress: ''\nwebrtcLocalTCPAddress: 127.0.0.1:{tcp}\nwebrtcIPsFromInterfaces: no\n\
         webrtcAdditionalHosts: [127.0.0.1]\npaths:\n  cam:\n"
    );
    let dir = scratch("mediamtx-tcp");
    let file = dir.join("mediamtx.yml");
    std::fs::write(&file, config).unwrap();
    let mut command = Command::new(binary);
    command.arg(&file);
    let _server = spawn(command, dir);
    wait_tcp(rtsp).await;
    wait_tcp(http).await;
    let _camera = ffmpeg_camera(rtsp);
    pull_over_tcp(http, "/cam/whep").await;
}

#[tokio::test]
async fn the_engine_pulls_over_tcp_from_a_go2rtc_listening_on_tcp_only() {
    let Some(binary) = binary("OXRTC_GO2RTC", GO2RTC) else { return };
    let Some(mtx) = binary_mtx() else { return };
    if !ffmpeg_path().exists() {
        return skip("no ffmpeg");
    }
    let (_hub, rtsp, _) = mediamtx(mtx).await;
    let _camera = ffmpeg_camera(rtsp);
    let [api, webrtc] = [(); 2].map(|()| free_port());
    let config = format!(
        "api: {{listen: \"127.0.0.1:{api}\"}}\nrtsp: {{listen: \"\"}}\nsrtp: {{listen: \"\"}}\n\
         webrtc: {{listen: \"127.0.0.1:{webrtc}/tcp\", candidates: [\"127.0.0.1:{webrtc}\"], \
         ice_servers: [], filters: {{networks: [tcp4], loopback: true}}}}\n\
         streams:\n  cam: rtsp://127.0.0.1:{rtsp}/cam\n"
    );
    let dir = scratch("go2rtc-tcp");
    let file = dir.join("go2rtc.yaml");
    std::fs::write(&file, config).unwrap();
    let mut command = Command::new(binary);
    command.arg("-config").arg(&file);
    let _server = spawn(command, dir);
    wait_tcp(api).await;
    wait_tcp(webrtc).await;
    pull_over_tcp(api, "/api/webrtc?src=cam").await;
}

/// An answer whose only candidate is a TCP passive one at `port`, to the
/// offer of a session opened with `config`; the session, the answer taken.
async fn offered_a_tcp_candidate(mut config: PeerConfig, port: u16) -> Box<dyn oxrtc_core::PeerSession> {
    config.timeouts.handshake = std::time::Duration::from_secs(3);
    let (pull, other) = (pulled("tcp").await, pulled("tcp-answer").await);
    pull.subscription.abort();
    other.subscription.abort();
    let client = WebRtcClient::default();
    let session = client.open(config, pull.sink.clone(), CancellationToken::new()).unwrap();
    let answerer = client.open(loopback_config(), other.sink.clone(), CancellationToken::new()).unwrap();
    let offer = session.offer(&[PeerMedia::recv(MediaKind::Video, vec![Codec::H264])]).await.unwrap();
    let answer = answerer.accept_offer(&offer).await.unwrap();
    let mut said = String::new();
    for line in answer.lines().filter(|l| !l.starts_with("a=candidate:")) {
        said.push_str(line);
        said.push_str("\r\n");
        if line.starts_with("a=mid:") {
            said.push_str(&format!("a=candidate:1 1 tcp 1671430143 127.0.0.1 {port} typ host tcptype passive\r\n"));
        }
    }
    session.accept_answer(&said).await.unwrap();
    session
}

/// The session's UDP has nobody to talk to: with only a TCP candidate on the
/// other side there is no pair until a connection opens, which must not end
/// the session. What arrives on the connection is a framed STUN request.
#[tokio::test]
async fn a_tcp_candidate_is_dialled_with_framed_checks_and_a_silent_one_fails_in_the_handshake_time() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let session = offered_a_tcp_candidate(loopback_config(), listener.local_addr().unwrap().port()).await;
    let (mut stream, _) = tokio::time::timeout(common::WAIT, listener.accept()).await.expect("dialled").unwrap();
    let mut head = [0u8; 10];
    stream.read_exact(&mut head).await.unwrap();
    assert_eq!(head[2..4], [0, 1], "a binding request behind its length");
    assert_eq!(head[6..10], [0x21, 0x12, 0xa4, 0x42], "the STUN magic cookie");
    let error = session.connected().await.unwrap_err().to_string();
    assert!(error.contains("did not connect within 3 s"), "{error}");
}

/// The admission rule holds for TCP as for UDP: a peer reached over a public
/// address does not make this server connect to a loopback port.
#[tokio::test]
async fn a_public_peer_s_loopback_tcp_candidate_is_never_connected_to() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = loopback_config();
    config.signalling_ip = Some("93.184.216.34".parse().unwrap());
    let session = offered_a_tcp_candidate(config, listener.local_addr().unwrap().port()).await;
    let heard = tokio::time::timeout(std::time::Duration::from_secs(3), listener.accept()).await;
    assert!(heard.is_err(), "a connection was made");
    assert!(session.stats().candidates_refused >= 1);
}
