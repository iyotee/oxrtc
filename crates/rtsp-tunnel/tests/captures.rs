//! The bytes the reference binaries really put on the wire, read by the codecs.
//!
//! `tests/data/*.bin` were captured on 2026-12-06 on the loopback with
//! `scripts/capture_tunnels.py`: FFmpeg 8.0.1 `-rtsp_transport http` against
//! MediaMTX 1.21.3, MediaMTX's own `rtsp+http://` and `rtsp+ws://` sources
//! against another MediaMTX, and go2rtc 1.9.15's `#transport=ws://`. The two
//! server captures are cut after a few kilobytes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use oxrtc_rtsp_tunnel::head::{Expect, Start};
use oxrtc_rtsp_tunnel::quicktime::{self, Half};
use oxrtc_rtsp_tunnel::{Base64Stream, Control, Decoder, Head, Side, parse_head, websocket};

const FFMPEG_GET: &[u8] = include_bytes!("data/ffmpeg-http-get.bin");
const FFMPEG_POST: &[u8] = include_bytes!("data/ffmpeg-http-post.bin");
const MEDIAMTX_ANSWER: &[u8] = include_bytes!("data/mediamtx-http-get-answer.bin");
const GORTSPLIB_GET: &[u8] = include_bytes!("data/mediamtx-client-http-get.bin");
const GORTSPLIB_POST: &[u8] = include_bytes!("data/mediamtx-client-http-post.bin");
const GORTSPLIB_WS: &[u8] = include_bytes!("data/mediamtx-client-ws.bin");
const MEDIAMTX_WS: &[u8] = include_bytes!("data/mediamtx-server-ws.bin");
const GO2RTC_WS_REQUEST: &[u8] = include_bytes!("data/go2rtc-client-ws-request.bin");
const GO2RTC_WS_FRAMES: &[u8] = include_bytes!("data/go2rtc-client-ws-frames.bin");

fn split(bytes: &[u8], expect: Expect) -> (Head, &[u8]) {
    let (head, used) = parse_head(bytes, expect).unwrap().unwrap();
    (head, &bytes[used..])
}

/// A tunnel's two captured requests: the cookie they share, and what the
/// `POST`'s body decodes to, the same however it is cut.
fn tunnel(get: &[u8], post: &[u8]) -> (String, String) {
    let (head, rest) = split(get, Expect::Request);
    assert!(rest.is_empty() && quicktime::is_tunnel(&head));
    let get = quicktime::read_request(&head).unwrap();
    assert_eq!((get.half, get.target.as_str(), get.origin), (Half::Get, "/cam", None));
    let (head, body) = split(post, Expect::Request);
    let post = quicktime::read_request(&head).unwrap();
    assert_eq!((post.half, &post.cookie), (Half::Post, &get.cookie));
    let decode = |size: usize| {
        let mut stream = Base64Stream::new();
        let mut out = Vec::new();
        for chunk in body.chunks(size) {
            stream.decode(chunk, &mut out).unwrap();
        }
        assert_eq!(stream.held(), 0);
        out
    };
    let whole = decode(body.len());
    for size in 1..=9 {
        assert_eq!(decode(size), whole, "chunks of {size}");
    }
    (get.cookie, String::from_utf8(whole).unwrap())
}

fn methods(rtsp: &str) -> Vec<&str> {
    rtsp.lines().filter(|l| l.ends_with(" RTSP/1.0")).filter_map(|l| l.split(' ').next()).collect()
}

#[test]
fn ffmpeg_s_http_tunnel_is_read() {
    let (cookie, rtsp) = tunnel(FFMPEG_GET, FFMPEG_POST);
    assert_eq!(cookie.len(), 16);
    assert!(rtsp.starts_with("OPTIONS rtsp://127.0.0.1:"), "{rtsp}");
    assert_eq!(methods(&rtsp), ["OPTIONS", "DESCRIBE", "SETUP", "SETUP", "PLAY", "TEARDOWN"]);
}

#[test]
fn mediamtx_s_http_tunnel_client_is_read() {
    let (cookie, rtsp) = tunnel(GORTSPLIB_GET, GORTSPLIB_POST);
    assert_eq!(cookie.len(), 32);
    assert_eq!(methods(&rtsp)[..5], ["OPTIONS", "DESCRIBE", "SETUP", "SETUP", "PLAY"]);
}

#[test]
fn mediamtx_s_answer_to_a_get_is_ours_and_rtsp_follows_it() {
    let (head, rest) = split(MEDIAMTX_ANSWER, Expect::Response);
    quicktime::check_response(&head).unwrap();
    assert!(rest.starts_with(b"RTSP/1.0 200 OK\r\n"));
    assert_eq!(&MEDIAMTX_ANSWER[..MEDIAMTX_ANSWER.len() - rest.len()], quicktime::response(false));
}

/// The frames after an upgrade, read whole and byte by byte: the same.
fn frames(side: Side, bytes: &[u8]) -> (Vec<u8>, Vec<Control>) {
    let read = |size: usize| {
        let mut decoder = Decoder::new(side);
        let (mut data, mut controls) = (Vec::new(), Vec::new());
        for chunk in bytes.chunks(size) {
            decoder.decode(chunk, &mut data, &mut controls).unwrap();
        }
        (data, controls)
    };
    let whole = read(bytes.len());
    assert_eq!(read(1), whole);
    assert_eq!(read(7), whole);
    whole
}

#[test]
fn mediamtx_s_websocket_client_and_server_are_read() {
    let (head, sent) = split(GORTSPLIB_WS, Expect::Request);
    let upgrade = websocket::read_upgrade(&head).unwrap();
    assert_eq!((upgrade.target.as_str(), upgrade.protocol), ("/", Some(websocket::PROTOCOL_ONVIF)));
    let key = head.header("Sec-WebSocket-Key").unwrap();

    let (answer, received) = split(MEDIAMTX_WS, Expect::Response);
    websocket::check_response(&answer, key).unwrap();
    assert_eq!(answer.header("Sec-WebSocket-Protocol"), None, "MediaMTX echoes none");
    assert_eq!(answer.start, Start::Response { status: 101, http_1_0: false });

    let (requests, controls) = frames(Side::Server, sent);
    assert!(requests.starts_with(b"OPTIONS rtsp://127.0.0.1:") && controls.is_empty());
    let (replies, _) = frames(Side::Client, received);
    assert!(replies.starts_with(b"RTSP/1.0 200 OK\r\nCSeq: 1\r\n"));
    // Interleaved RTP follows the replies inside the same binary messages.
    assert!(replies.len() > 4000);
}

#[test]
fn go2rtc_s_websocket_client_is_read() {
    let (head, rest) = split(GO2RTC_WS_REQUEST, Expect::Request);
    assert!(rest.is_empty());
    let upgrade = websocket::read_upgrade(&head).unwrap();
    assert_eq!((upgrade.target.as_str(), upgrade.protocol), ("/rtsp-over-websocket", Some("binary")));
    let (requests, controls) = frames(Side::Server, GO2RTC_WS_FRAMES);
    // go2rtc starts with DESCRIBE, not OPTIONS.
    assert!(requests.starts_with(b"DESCRIBE rtsp://127.0.0.1:") && controls.is_empty());
}
