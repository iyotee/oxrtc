//! RTSP inside a WebSocket or an HTTP tunnel (F13T2): `rtsp+ws://`, `rtsps+ws://`,
//! `rtsp+http://`, `rtsps+http://` and go2rtc's `#transport=ws://`, against a fake
//! camera behind a tunnel front, the server side of both tunnels.
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::camera::{FakeCamera, Script, demand, header};
use common::front::{Auth, TunnelFront, header as head_header};
use common::tls::identity;
use oxrtc_core::{Codec, MediaKind, Stream};

const WAIT: Duration = Duration::from_secs(10);

async fn frames(stream: &Arc<Stream>, at_least: u64) {
    common::wait_state(stream, WAIT, |_| stream.snapshot().sources[0].frames >= at_least).await;
}

/// Plays `source` for two pictures and returns the tracks it announced.
async fn plays(source: &str) -> (Arc<Stream>, Vec<oxrtc_core::TrackInfo>) {
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[source.to_owned()]).unwrap();
    let viewer = demand(&stream);
    frames(&stream, 2).await;
    let tracks = stream.snapshot().sources[0].tracks.clone();
    viewer.abort();
    (stream, tracks)
}

fn assert_h264(tracks: &[oxrtc_core::TrackInfo]) {
    assert_eq!((tracks[0].kind, tracks[0].codec), (MediaKind::Video, Codec::H264), "{tracks:?}");
}

/// The tunnel's first head says what the client is: the subprotocol of ONVIF's
/// specification, as MediaMTX sends it, on a `/` target, as gortsplib asks.
#[tokio::test]
async fn rtsp_plus_ws_plays_through_a_websocket() {
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let front = TunnelFront::start(camera.port, Auth::None, None).await;
    let (stream, tracks) = plays(&format!("rtsp+ws://admin:hunter2@127.0.0.1:{}/cam#timeout=30", front.port)).await;
    assert_h264(&tracks);
    let heads = front.heads();
    assert!(heads[0].starts_with("GET / HTTP/1.1\r\n"), "{heads:?}");
    assert_eq!(head_header(&heads[0], "Sec-WebSocket-Protocol"), Some("rtsp.onvif.org"));
    assert_eq!(head_header(&heads[0], "Host"), Some(format!("127.0.0.1:{}", front.port).as_str()));
    assert!(head_header(&heads[0], "User-Agent").unwrap().starts_with("oxrtc/"));
    // The password is asked for, never volunteered.
    assert!(head_header(&heads[0], "Authorization").is_none(), "{heads:?}");
    // The camera was spoken to in RTSP, over TCP, at the URL the source names.
    let requests = camera.requests();
    let describe = requests.iter().find(|r| r.starts_with("DESCRIBE ")).expect("a DESCRIBE");
    assert!(describe.starts_with(&format!("DESCRIBE rtsp://127.0.0.1:{}/cam ", front.port)), "{describe}");
    assert!(
        requests.iter().filter(|r| r.starts_with("SETUP ")).all(|s| header(s, "Transport").unwrap().contains("TCP"))
    );
    let shown = stream.snapshot().sources[0].url.clone();
    assert!(!shown.contains("hunter2"), "{shown}");
}

/// FFmpeg's and gortsplib's tunnel: a GET down, a base64 POST up, joined by a cookie.
#[tokio::test]
async fn rtsp_plus_http_plays_through_the_quicktime_tunnel() {
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let front = TunnelFront::start(camera.port, Auth::None, None).await;
    let (stream, tracks) = plays(&format!("rtsp+http://127.0.0.1:{}/cam#timeout=30", front.port)).await;
    assert_h264(&tracks);
    let heads = front.heads();
    assert!(heads[0].starts_with("GET /cam HTTP/1.1\r\n"), "{heads:?}");
    assert!(heads[1].starts_with("POST /cam HTTP/1.1\r\n"), "{heads:?}");
    let cookie = head_header(&heads[0], "x-sessioncookie").unwrap();
    assert_eq!(head_header(&heads[1], "x-sessioncookie"), Some(cookie));
    assert_eq!(head_header(&heads[0], "Accept"), Some("application/x-rtsp-tunnelled"));
    assert_eq!(head_header(&heads[1], "Content-Type"), Some("application/x-rtsp-tunnelled"));
    assert!(camera.requests().iter().any(|r| r.starts_with(&format!("DESCRIBE rtsp://127.0.0.1:{}/cam ", front.port))));
    let _ = stream;
}

/// go2rtc's dialect: the RTSP URL is the camera's, the WebSocket is a front of
/// its own, asked for `binary` on the path it names, with its own credentials.
#[tokio::test]
async fn go2rtcs_transport_ws_tunnels_the_connection_to_the_front() {
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let front = TunnelFront::start(camera.port, Auth::None, None).await;
    let source =
        format!("rtsp://10.9.9.9:554/live#transport=ws://127.0.0.1:{}/rtspoverwebsocket?k=1#timeout=30", front.port);
    let (_, tracks) = plays(&source).await;
    assert_h264(&tracks);
    let heads = front.heads();
    assert!(heads[0].starts_with("GET /rtspoverwebsocket?k=1 HTTP/1.1\r\n"), "{heads:?}");
    assert_eq!(head_header(&heads[0], "Sec-WebSocket-Protocol"), Some("binary"));
    // The RTSP URL names the camera as written, whatever the tunnel's host is.
    assert!(camera.requests().iter().any(|r| r.starts_with("DESCRIBE rtsp://10.9.9.9:554/live ")));
}

/// A tunnel to this very server is a tunnel, not an alias of one of its streams.
#[tokio::test]
async fn a_tunnel_to_a_loopback_port_of_the_server_is_not_an_alias() {
    let hub = common::hub(vec![8554]);
    let stream = hub.upsert("cam", &["rtsp+ws://127.0.0.1:8554/other#timeout=30".to_owned()]).unwrap();
    // Not the alias a plain rtsp:// URL would be: it connects (and here finds nobody).
    assert!(stream.snapshot().sources[0].url.starts_with("rtsp+ws://"));
    let hub = common::hub(vec![8554]);
    hub.upsert("cam", &["rtsp://127.0.0.1:8554/other#transport=ws://127.0.0.1:1/".to_owned()]).unwrap();
}

/// The server's `401` is answered from the URL's user information, once, never
/// before it is asked, with the method of each request (Digest).
#[tokio::test]
async fn a_digest_challenge_is_answered_on_both_tunnels() {
    for (scheme, extra) in [("rtsp+ws", ""), ("rtsp+http", "")] {
        let camera = FakeCamera::start(Script::PlayThenFrames).await;
        let auth = Auth::Digest { user: "admin".into(), pass: "p@ss".into() };
        let front = TunnelFront::start(camera.port, auth, None).await;
        let source = format!("{scheme}://admin:p%40ss@127.0.0.1:{}/cam{extra}#timeout=30", front.port);
        let (_, tracks) = plays(&source).await;
        assert_h264(&tracks);
        let heads = front.heads();
        assert!(head_header(&heads[0], "Authorization").is_none(), "{scheme}: {heads:?}");
        let digests =
            heads.iter().filter(|h| head_header(h, "Authorization").is_some_and(|a| a.starts_with("Digest "))).count();
        assert!(digests >= if scheme == "rtsp+ws" { 1 } else { 2 }, "{scheme}: {heads:?}");
        assert!(
            heads.iter().all(|h| !h.contains("p@ss") && !h.contains("p%40ss")),
            "{scheme}: password in a request line"
        );
    }
}

#[tokio::test]
async fn a_basic_challenge_is_answered_for_the_websockets_own_credentials() {
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let auth = Auth::Basic { user: "tunnel".into(), pass: "door".into() };
    let front = TunnelFront::start(camera.port, auth, None).await;
    let source = format!("rtsp://127.0.0.1:554/live#transport=ws://tunnel:door@127.0.0.1:{}/ws#timeout=30", front.port);
    let (_, tracks) = plays(&source).await;
    assert_h264(&tracks);
    let heads = front.heads();
    assert_eq!(heads.len(), 2, "{heads:?}");
    assert!(head_header(&heads[0], "Authorization").is_none());
    assert_eq!(head_header(&heads[1], "Authorization"), Some("Basic dHVubmVsOmRvb3I="));
    // The RTSP URL had no credentials: the tunnel's were not lent to the camera.
    assert!(camera.requests().iter().all(|r| header(r, "Authorization").is_none()));
}

/// A wrong password is told as that, without the password.
#[tokio::test]
async fn a_refused_login_is_said_and_never_shows_the_password() {
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let auth = Auth::Digest { user: "admin".into(), pass: "right".into() };
    let front = TunnelFront::start(camera.port, auth, None).await;
    let hub = common::hub(vec![]);
    let stream =
        hub.upsert("cam", &[format!("rtsp+ws://admin:wrong@127.0.0.1:{}/cam#timeout=30", front.port)]).unwrap();
    let viewer = demand(&stream);
    let error = common::retry_error(&stream, WAIT).await;
    viewer.abort();
    assert!(error.contains("401"), "{error}");
    assert!(!error.contains("wrong") && !error.contains("admin"), "{error}");
    assert!(camera.requests().is_empty(), "the camera was reached through a tunnel that refused");
}

/// A redirect is never followed: the tunnel goes to the host the source names.
#[tokio::test]
async fn a_redirect_is_an_error_and_is_not_followed() {
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    for scheme in ["rtsp+ws", "rtsp+http"] {
        let front = TunnelFront::start(camera.port, Auth::Redirect(302), None).await;
        let hub = common::hub(vec![]);
        let stream = hub.upsert("cam", &[format!("{scheme}://127.0.0.1:{}/cam#timeout=30", front.port)]).unwrap();
        let viewer = demand(&stream);
        let error = common::retry_error(&stream, WAIT).await;
        viewer.abort();
        assert!(error.contains("302") && error.contains("redirect is not followed"), "{scheme}: {error}");
        assert_eq!(front.heads().len(), 1, "{scheme}: asked again after a redirect");
    }
}

/// A server that is not a tunnel front (a plain RTSP camera) is said to be one that does not answer HTTP.
#[tokio::test]
async fn a_server_that_does_not_speak_http_is_said_so() {
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[format!("rtsp+ws://127.0.0.1:{}/cam#timeout=30", camera.port)]).unwrap();
    let viewer = demand(&stream);
    let error = common::retry_error(&stream, WAIT).await;
    viewer.abort();
    assert!(error.contains("not HTTP") || error.contains("closed the connection"), "{error}");
}

/// `rtsps+ws`, `rtsps+http` and `#transport=wss://`: TLS under the tunnel.
#[tokio::test]
async fn the_secure_tunnels_play_over_tls() {
    for source in ["rtsps+ws://127.0.0.1:{}/cam#timeout=30", "rtsps+http://127.0.0.1:{}/cam#timeout=30"] {
        let (_, acceptor) = identity(&["127.0.0.1"]);
        let camera = FakeCamera::start(Script::PlayThenFrames).await;
        let front = TunnelFront::start(camera.port, Auth::None, Some(acceptor)).await;
        let (_, tracks) = plays(&source.replace("{}", &front.port.to_string())).await;
        assert_h264(&tracks);
        assert!(!front.heads().is_empty());
    }
    let (_, acceptor) = identity(&["127.0.0.1"]);
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let front = TunnelFront::start(camera.port, Auth::None, Some(acceptor)).await;
    let source = format!("rtsp://10.9.9.9/live#transport=wss://127.0.0.1:{}/ws#timeout=30", front.port);
    let (_, tracks) = plays(&source).await;
    assert_h264(&tracks);
}

/// `#verify` holds a tunnel's TLS to the same check an `rtsps` source gets.
#[tokio::test]
async fn verify_refuses_a_tunnels_certificate_nobody_trusts() {
    let (_, acceptor) = identity(&["127.0.0.1"]);
    let camera = FakeCamera::start(Script::PlayThenFrames).await;
    let front = TunnelFront::start(camera.port, Auth::None, Some(acceptor)).await;
    let hub = common::hub(vec![]);
    let stream = hub.upsert("cam", &[format!("rtsps+ws://127.0.0.1:{}/cam#verify#timeout=30", front.port)]).unwrap();
    let viewer = demand(&stream);
    let error = common::retry_error(&stream, WAIT).await;
    viewer.abort();
    assert!(error.contains("UnknownIssuer"), "{error}");
    assert!(front.heads().is_empty(), "a request went out over an unverified connection");
}

/// What a tunnel source may say is held to what a tunnel can do.
#[tokio::test]
async fn options_that_contradict_a_tunnel_are_refused_when_the_stream_is_made() {
    let hub = common::hub(vec![]);
    for bad in [
        "rtsp+ws://h/x#transport=udp",
        "rtsp+http://h/x#transport=ws://h2/",
        "rtsps+ws://h/x#transport=wss://h2/",
        "rtsp+ws://h/x#verify",
        "rtsps://h/x#transport=ws://h2/",
        "rtspx://h/x#transport=wss://h2/",
    ] {
        let error = hub.upsert("cam", &[bad.to_owned()]);
        assert!(error.is_err(), "{bad} was accepted");
    }
    for good in ["rtsp+ws://h/x#transport=tcp", "rtsps+http://h/x#verify", "rtsp://h/x#transport=wss://h2/ws#insecure"]
    {
        hub.upsert("ok", &[good.to_owned()]).unwrap_or_else(|e| panic!("{good}: {e:?}"));
    }
}
