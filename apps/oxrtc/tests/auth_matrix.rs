//! The cross-protocol matrix of authentication (F20P3): the principals and the
//! decision table of `oxrtc_auth::testkit`, put to each listener that asks an
//! `Authorizer`, on its own wire.
//!
//! The server is the API's real router on a real socket behind a real engine.
//! It is put together here and not by the binary, which does not yet hand the
//! `auth:` section's engine to its listeners (F20A5).
//!
//! A listener that does not ask the contract yet has a stub at the end, with the
//! client command its lane switches it on with. The stub is checked: once the
//! listener's sources name the contract, `no_stub_outlives_its_listeners_wiring`
//! fails until the probe is written.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use oxrtc_api::{ApiState, Auth};
use oxrtc_auth::testkit::{self, Outcome, Probe, Report, TARGETS, Who};
use oxrtc_core::auth::{Action, Protocol};
use oxrtc_core::{CancellationToken, Drivers, Hub, Limits};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// How a protocol asks for one action on a stream.
#[derive(Clone, Copy)]
struct Message {
    action: Action,
    method: &'static str,
    /// The target: the stream's name replaces `{}`, else follows it (nothing
    /// does for `api`).
    path: &'static str,
}

const fn message(action: Action, method: &'static str, path: &'static str) -> Message {
    Message { action, method, path }
}

/// The API with no stream at all: a request that passes authentication is
/// answered at once (`404`, or the upgrade), and nothing is started.
struct Server {
    addr: SocketAddr,
    cancel: CancellationToken,
}

impl Server {
    async fn start() -> Self {
        let engine = testkit::engine().expect("the fixture assembles");
        let hub = Hub::new(Drivers::new(), Limits::default());
        let state = ApiState::new(hub, "matrix", Auth::users(Arc::new(engine)));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cancel = CancellationToken::new();
        tokio::spawn(oxrtc_api::serve(listener, oxrtc_api::router(state), cancel.clone()));
        Server { addr, cancel }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Wire {
    addr: SocketAddr,
    protocol: Protocol,
    messages: &'static [Message],
}

impl Probe for Wire {
    fn protocol(&self) -> Protocol {
        self.protocol
    }

    fn carries(&self, action: Action) -> bool {
        self.messages.iter().any(|m| m.action == action)
    }

    async fn attempt(&mut self, who: Who, action: Action, name: &str) -> Outcome {
        let message = self.messages.iter().find(|m| m.action == action).expect("carried");
        let target = if message.path.contains("{}") {
            message.path.replace("{}", name)
        } else {
            format!("{}{name}", message.path)
        };
        let status = status_of(self.addr, message.method, &target, who.password()).await;
        match status {
            Some(401) if who.password().is_none() => Outcome::Challenged,
            Some(401 | 403) => Outcome::Refused,
            Some(429) => Outcome::Banned,
            // Past authentication: what the request itself was answered.
            Some(101 | 200..=299 | 400 | 404 | 501) => Outcome::Allowed,
            other => {
                eprintln!("{} {target} as {who:?}: {other:?}", message.method);
                Outcome::Closed
            }
        }
    }
}

/// The status of one request, read from the first line of the answer: an
/// upgrade or a stream would never end.
async fn status_of(addr: SocketAddr, method: &str, target: &str, password: Option<(&str, &str)>) -> Option<u16> {
    let mut socket = TcpStream::connect(addr).await.ok()?;
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: {addr}\r\n");
    if let Some((user, pass)) = password {
        let credential = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
        head.push_str(&format!("Authorization: Basic {credential}\r\n"));
    }
    if target.starts_with("/api/ws") {
        head.push_str("Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n");
        head.push_str("Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n");
    } else if method == "POST" {
        head.push_str("Connection: close\r\nContent-Type: application/sdp\r\nContent-Length: 5\r\n\r\nv=0\r\n");
    } else {
        head.push_str("Connection: close\r\nContent-Length: 0\r\n\r\n");
    }
    socket.write_all(head.as_bytes()).await.ok()?;
    let mut answer = Vec::new();
    let read = async {
        while !answer.windows(2).any(|w| w == b"\r\n") {
            let mut some = [0u8; 512];
            let count = socket.read(&mut some).await.ok()?;
            if count == 0 {
                return None;
            }
            answer.extend_from_slice(some.get(..count)?);
        }
        std::str::from_utf8(&answer).ok()?.split(' ').nth(1)?.parse().ok()
    };
    tokio::time::timeout(Duration::from_secs(20), read).await.ok()?
}

async fn matrix(protocol: Protocol, messages: &'static [Message]) {
    let server = Server::start().await;
    let mut wire = Wire { addr: server.addr, protocol, messages };
    let Report { asked, wrong } = testkit::run(&mut wire).await;
    assert_eq!(wrong, Vec::<String>::new());
    let carried = TARGETS.iter().filter(|(action, _)| wire.carries(*action)).count();
    assert!(carried > 0);
    // Eight principals the internal method can check.
    assert_eq!(asked, 8 * carried);
}

#[tokio::test]
async fn the_api_gives_the_tables_verdicts() {
    const API: [Message; 5] = [
        message(Action::Read, "GET", "/api/stream.mp4?src="),
        message(Action::Playback, "GET", "/api/recordings/list?src="),
        message(Action::Streams, "DELETE", "/api/streams?src="),
        message(Action::Talk, "DELETE", "/api/talk?dst="),
        message(Action::Api, "GET", "/api/log?"),
    ];
    matrix(Protocol::Http, &API).await;
}

#[tokio::test]
async fn the_stills_and_motion_jpeg_give_the_tables_verdicts() {
    const FRAME_JPEG: [Message; 1] = [message(Action::Read, "GET", "/api/frame.jpeg?src=")];
    const FRAME_MP4: [Message; 1] = [message(Action::Read, "GET", "/api/frame.mp4?src=")];
    const MJPEG: [Message; 1] = [message(Action::Read, "GET", "/api/stream.mjpeg?src=")];
    for messages in [&FRAME_JPEG, &FRAME_MP4, &MJPEG] {
        matrix(Protocol::Http, messages).await;
    }
}

#[tokio::test]
async fn hls_gives_the_tables_verdicts() {
    const HLS: [Message; 1] = [message(Action::Read, "GET", "/api/stream.m3u8?src=")];
    matrix(Protocol::Hls, &HLS).await;
}

#[tokio::test]
async fn whep_and_whip_give_the_tables_verdicts() {
    const WEBRTC: [Message; 2] =
        [message(Action::Read, "POST", "/api/webrtc?src="), message(Action::Publish, "POST", "/api/webrtc?dst=")];
    matrix(Protocol::Webrtc, &WEBRTC).await;
}

/// MSE, MP4 and WebRTC signalling all go through `/api/ws`, whose credential and
/// stream are checked at the upgrade.
#[tokio::test]
async fn the_websocket_gives_the_tables_verdicts() {
    const SOCKET: [Message; 2] =
        [message(Action::Read, "GET", "/api/ws?src="), message(Action::Publish, "GET", "/api/ws?dst=")];
    matrix(Protocol::Webrtc, &SOCKET).await;
    // An empty `src=` is no source: the socket is the publisher's of `dst`.
    const EMPTY_SRC: [Message; 1] = [message(Action::Publish, "GET", "/api/ws?src=&dst=")];
    matrix(Protocol::Webrtc, &EMPTY_SRC).await;
}

/// MediaMTX's WebRTC addresses, where the name is in the path.
#[tokio::test]
async fn mediamtx_whep_and_whip_addresses_give_the_tables_verdicts() {
    const WHEP: [Message; 1] = [message(Action::Read, "POST", "/{}/whep")];
    const WHIP: [Message; 1] = [message(Action::Publish, "POST", "/{}/whip")];
    for messages in [&WHEP, &WHIP] {
        matrix(Protocol::Webrtc, messages).await;
    }
}

/// The listeners that have no probe yet: the sources whose naming of the
/// contract ends each stub's excuse.
const STUBS: [(&str, &str); 7] = [
    ("rtsp", "crates/rtsp-server/src"),
    ("rtmp", "crates/rtmp/src"),
    ("srt", "crates/srt/src"),
    ("moq", "crates/moq/src"),
    ("playback", "apps/oxrtc/src/recordings.rs"),
    ("metrics", "apps/oxrtc/src/observe.rs"),
    ("pprof", "apps/oxrtc/src/diag.rs"),
];

fn names_the_contract(path: &Path) -> bool {
    if path.is_dir() {
        return std::fs::read_dir(path).unwrap().any(|entry| names_the_contract(&entry.unwrap().path()));
    }
    std::fs::read_to_string(path).is_ok_and(|text| text.contains("oxrtc_core::auth"))
}

#[test]
fn no_stub_outlives_its_listeners_wiring() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(names_the_contract(&root.join("crates/api/src/authz")), "the check finds nothing anywhere");
    for (protocol, sources) in STUBS {
        assert!(
            !names_the_contract(&root.join(sources)),
            "{sources} asks the contract: write the {protocol} probe in apps/oxrtc/tests/auth_matrix.rs and drop its stub"
        );
    }
}

/// RTSP (F20P1): DESCRIBE is Read, ANNOUNCE is Publish.
/// `ffprobe -rtsp_transport tcp rtsp://viewer:viewer-pw@127.0.0.1:PORT/cam1`
/// and `ffmpeg -re -i IN -c copy -f rtsp rtsp://publisher:publisher-pw@127.0.0.1:PORT/cam1`.
#[test]
#[ignore = "RTSP does not ask the contract yet (F20P1)"]
fn rtsp_gives_the_tables_verdicts() {
    panic!("no probe yet: F20P1");
}

/// RTMP (F10): `ffmpeg -re -i IN -c copy -f flv rtmp://publisher:publisher-pw@127.0.0.1:PORT/app/cam1`
/// (FFmpeg's userinfo, the Adobe challenge) and
/// `rtmp://127.0.0.1:PORT/app/cam1?user=viewer&pass=viewer-pw`.
#[test]
#[ignore = "no RTMP listener asks the contract yet (F10)"]
fn rtmp_gives_the_tables_verdicts() {
    panic!("no probe yet: the RTMP lane");
}

/// SRT (F15): `ffmpeg -i "srt://127.0.0.1:PORT?streamid=read:cam1:viewer:viewer-pw" -f null -`,
/// and `streamid=publish:cam1:publisher:publisher-pw` to publish.
#[test]
#[ignore = "no SRT listener on main yet (F15)"]
fn srt_gives_the_tables_verdicts() {
    panic!("no probe yet: the SRT lane");
}

/// MoQ (F36): a credential is carried as over HTTP.
#[test]
#[ignore = "no MoQ listener on main yet (F36)"]
fn moq_gives_the_tables_verdicts() {
    panic!("no probe yet: the MoQ lane");
}

/// The playback listener (F19):
/// `curl -u admin:admin-pw "http://127.0.0.1:PORT/list?path=cam1"` is Playback.
#[test]
#[ignore = "the playback listener keeps its own credential (F20A5)"]
fn playback_listener_gives_the_tables_verdicts() {
    panic!("no probe yet: F20A5");
}

/// The metrics listener (F21): `curl -u USER:PASS http://127.0.0.1:PORT/metrics`
/// is Metrics; the table gains the action with its principal.
#[test]
#[ignore = "the metrics page keeps its own credential (D166, F20A5)"]
fn metrics_gives_the_tables_verdicts() {
    panic!("no probe yet: F20A5");
}

/// The profiler (F21): `curl -u USER:PASS http://127.0.0.1:PORT/debug/pprof/` is
/// Pprof; the table gains the action with its principal.
#[test]
#[ignore = "the profiler keeps its own credential (F20A5)"]
fn pprof_gives_the_tables_verdicts() {
    panic!("no probe yet: F20A5");
}
