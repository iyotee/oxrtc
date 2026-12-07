//! What the codecs write, understood by real peers on the loopback.
//!
//! A few lines of RTSP server stand behind each tunnel: it answers `OPTIONS`
//! and `DESCRIBE`, and the test passes when the peer then asks to `SETUP` the
//! track, which it can only do after reading the description out of our
//! frames or through our HTTP answer.
//!
//! * FFmpeg `-rtsp_transport http` (the QuickTime client);
//! * go2rtc `#transport=ws://`;
//! * MediaMTX's `rtsp+ws://` and `rtsp+http://` sources, and our client side
//!   speaking both tunnels to a MediaMTX. Those are `#[ignore]`: CI has no
//!   MediaMTX (`OXRTC_MEDIAMTX=<binary> cargo test -p oxrtc-rtsp-tunnel
//!   --test peers -- --ignored`).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::time::Instant;

use common::{Listener, Process, TIMEOUT, free_port, read_head, rtsp};
use oxrtc_rtsp_tunnel::head::Expect;
use oxrtc_rtsp_tunnel::quicktime::{self, ClientTunnel, Half};
use oxrtc_rtsp_tunnel::{Base64Stream, Control, Decoder, Offer, Side, TableLimits, TunnelTable, frame, websocket};

/// A WebSocket tunnel server for one connection: the requests it read, up to
/// the first `SETUP`.
fn serve_websocket(listener: &Listener) -> (websocket::Upgrade, Vec<String>) {
    let mut stream = listener.accept();
    let (head, rest) = read_head(&mut stream, Expect::Request);
    let upgrade = websocket::read_upgrade(&head).expect("an upgrade request");
    stream.write_all(&websocket::response(&upgrade)).unwrap();
    let mut decoder = Decoder::new(Side::Server);
    let (mut data, mut controls, mut seen) = (Vec::new(), Vec::new(), Vec::new());
    let mut chunk = rest;
    loop {
        decoder.decode(&chunk, &mut data, &mut controls).unwrap();
        let mut out = Vec::new();
        for control in controls.drain(..) {
            if let Control::Ping(payload) = control {
                frame::write_frame(&mut out, frame::Opcode::Pong, true, &payload, None);
            }
        }
        while let Some(request) = rtsp::take_request(&mut data) {
            seen.push(request.clone());
            if request.starts_with("SETUP ") {
                return (upgrade, seen);
            }
            frame::write_data(&mut out, &rtsp::answer(&request), || None);
        }
        stream.write_all(&out).unwrap();
        chunk = vec![0; 4096];
        let n = stream.read(&mut chunk).unwrap();
        assert!(n > 0, "the peer closed after {seen:?}");
        chunk.truncate(n);
    }
}

/// An HTTP tunnel server for one pair: the requests it read, up to the first
/// `SETUP`.
fn serve_http(listener: &Listener) -> Vec<String> {
    let mut table = TunnelTable::new(TableLimits::default());
    let (mut down, mut up, rest) = loop {
        let mut stream = listener.accept();
        let (head, rest) = read_head(&mut stream, Expect::Request);
        let request = quicktime::read_request(&head).expect("a tunnel request");
        let address = stream.peer_addr().unwrap().ip();
        stream.write_all(&quicktime::response(request.http_1_0)).unwrap();
        match table.offer(&request.cookie, request.half, address, (stream, rest), Instant::now()) {
            Ok(Offer::Waiting) => {}
            Ok(Offer::Joined { get, post }) => break (get.0, post.0, post.1),
            Err((error, _)) => panic!("{error}"),
        }
    };
    let mut body = Base64Stream::new();
    let (mut data, mut seen) = (Vec::new(), Vec::new());
    let mut chunk = rest;
    loop {
        body.decode(&chunk, &mut data).unwrap();
        while let Some(request) = rtsp::take_request(&mut data) {
            seen.push(request.clone());
            if request.starts_with("SETUP ") {
                return seen;
            }
            down.write_all(&rtsp::answer(&request)).unwrap();
        }
        chunk = vec![0; 4096];
        let n = up.read(&mut chunk).unwrap();
        assert!(n > 0, "the peer closed after {seen:?}");
        chunk.truncate(n);
    }
}

fn described_then_set_up(seen: &[String]) {
    let methods: Vec<&str> = seen.iter().filter_map(|r| r.split(' ').next()).collect();
    assert!(methods.contains(&"DESCRIBE"), "{methods:?}");
    assert_eq!(methods.last(), Some(&"SETUP"), "{methods:?}");
}

#[test]
fn ffmpeg_reads_our_http_tunnel_answer() {
    let Some(ffmpeg) = common::ffmpeg() else { return };
    let listener = Listener::new();
    let url = format!("rtsp://127.0.0.1:{}/cam", listener.port);
    let _ffmpeg = Process::start(&ffmpeg, &["-v", "error", "-rtsp_transport", "http", "-i", &url, "-f", "null", "-"]);
    described_then_set_up(&serve_http(&listener));
}

#[test]
fn go2rtc_reads_our_upgrade_and_our_frames() {
    let Some(go2rtc) = common::go2rtc() else { return };
    let listener = Listener::new();
    let (api, port) = (free_port(), listener.port);
    let config = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\nrtsp:\n  listen: \"\"\nwebrtc:\n  listen: \"\"\nsrtp:\n  listen: \"\"\n\
         streams:\n  cam: rtsp://127.0.0.1:{port}/cam#transport=ws://127.0.0.1:{port}/rtsp\n"
    );
    let dir = common::TempDir::new("go2rtc");
    let file = dir.write("go2rtc.yaml", &config);
    let _go2rtc = Process::start(&go2rtc, &["-config", &file]);
    // A picture asked of go2rtc makes it connect to its source.
    // go2rtc's API listens before its streams are read, and answers 404 until
    // then: asked again until the answer is anything else.
    std::thread::spawn(move || {
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            if let Ok(mut http) = TcpStream::connect(("127.0.0.1", api)) {
                let _ = http.write_all(b"GET /api/frame.jpeg?src=cam HTTP/1.1\r\nHost: a\r\n\r\n");
                let _ = http.set_read_timeout(Some(TIMEOUT));
                let mut status = [0; 12];
                if http.read_exact(&mut status).is_err() || &status != b"HTTP/1.1 404" {
                    return;
                }
            }
            common::pause();
        }
    });
    let (upgrade, seen) = serve_websocket(&listener);
    assert_eq!((upgrade.protocol, upgrade.target.as_str()), (Some("binary"), "/rtsp"));
    described_then_set_up(&seen);
}

#[test]
#[ignore = "needs OXRTC_MEDIAMTX"]
fn mediamtx_s_websocket_source_reads_our_server() {
    let listener = Listener::new();
    let source = format!("rtsp+ws://127.0.0.1:{}/cam", listener.port);
    let _mediamtx = common::MediaMtx::start(&format!("  pulled:\n    source: {source}\n"));
    let (upgrade, seen) = serve_websocket(&listener);
    assert_eq!(upgrade.protocol, Some(websocket::PROTOCOL_ONVIF));
    described_then_set_up(&seen);
}

#[test]
#[ignore = "needs OXRTC_MEDIAMTX"]
fn mediamtx_s_http_source_reads_our_server() {
    let listener = Listener::new();
    let source = format!("rtsp+http://127.0.0.1:{}/cam", listener.port);
    let _mediamtx = common::MediaMtx::start(&format!("  pulled:\n    source: {source}\n"));
    described_then_set_up(&serve_http(&listener));
}

#[test]
#[ignore = "needs OXRTC_MEDIAMTX"]
fn our_websocket_client_is_answered_by_mediamtx() {
    let mediamtx = common::MediaMtx::start("  cam:\n");
    let mut stream = mediamtx.connect();
    let key = websocket::key([7; 16]);
    let request = websocket::ClientRequest {
        host: "127.0.0.1",
        target: "/cam",
        key: &key,
        protocol: websocket::PROTOCOL_ONVIF,
        authorization: None,
        user_agent: "oxrtc",
    };
    stream.write_all(&request.write().unwrap()).unwrap();
    let (head, mut received) = read_head(&mut stream, Expect::Response);
    websocket::check_response(&head, &key).unwrap();
    let mut out = Vec::new();
    frame::write_data(&mut out, &rtsp::options(mediamtx.port), || Some([0x12, 0x34, 0x56, 0x78]));
    stream.write_all(&out).unwrap();
    let mut decoder = Decoder::new(Side::Client);
    let (mut data, mut controls) = (Vec::new(), Vec::new());
    while !data.ends_with(b"\r\n\r\n") {
        decoder.decode(&received, &mut data, &mut controls).unwrap();
        if !data.ends_with(b"\r\n\r\n") {
            received = common::read_some(&mut stream);
        }
    }
    assert!(data.starts_with(b"RTSP/1.0 200 OK\r\n"), "{}", String::from_utf8_lossy(&data));
}

#[test]
#[ignore = "needs OXRTC_MEDIAMTX"]
fn our_http_tunnel_client_is_answered_by_mediamtx() {
    let mediamtx = common::MediaMtx::start("  cam:\n");
    let cookie = quicktime::cookie([9; 16]);
    let client =
        ClientTunnel { host: "127.0.0.1", target: "/cam", cookie: &cookie, authorization: None, user_agent: "oxrtc" };
    let mut down = mediamtx.connect();
    down.write_all(&client.request(Half::Get).unwrap()).unwrap();
    let (head, mut data) = read_head(&mut down, Expect::Response);
    quicktime::check_response(&head).unwrap();
    let mut up = mediamtx.connect();
    let mut post = client.request(Half::Post).unwrap();
    quicktime::write_body(&mut post, &rtsp::options(mediamtx.port));
    up.write_all(&post).unwrap();
    while !data.ends_with(b"\r\n\r\n") {
        data.extend(common::read_some(&mut down));
    }
    assert!(data.starts_with(b"RTSP/1.0 200 OK\r\n"), "{}", String::from_utf8_lossy(&data));
}
