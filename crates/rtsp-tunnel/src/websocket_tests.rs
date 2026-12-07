//! The upgrade of both sides.

use super::*;
use crate::head::{Expect, parse_head};

fn head(bytes: &[u8], expect: Expect) -> Head {
    parse_head(bytes, expect).unwrap().unwrap().0
}

fn upgrade(extra: &str) -> Result<Upgrade, UpgradeError> {
    let text = format!(
        "GET /cam HTTP/1.1\r\nHost: a\r\nConnection: keep-alive, Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{extra}\r\n"
    );
    read_upgrade(&head(text.as_bytes(), Expect::Request))
}

/// RFC 6455 section 1.3's example.
#[test]
fn the_accept_value_of_the_rfc() {
    assert_eq!(accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    assert_eq!(key(*b"the sample nonce"), "dGhlIHNhbXBsZSBub25jZQ==");
}

#[test]
fn either_rtsp_protocol_is_taken_and_named() {
    for (offer, taken) in [
        ("", None),
        ("Sec-WebSocket-Protocol: binary\r\n", Some("binary")),
        ("Sec-WebSocket-Protocol: rtsp.onvif.org\r\n", Some("rtsp.onvif.org")),
        ("Sec-WebSocket-Protocol: chat, binary, rtsp.onvif.org\r\n", Some("rtsp.onvif.org")),
        ("Sec-WebSocket-Protocol: chat\r\nSec-WebSocket-Protocol: binary\r\n", Some("binary")),
    ] {
        let read = upgrade(offer).unwrap();
        assert_eq!((read.protocol, read.target.as_str(), read.origin.as_deref()), (taken, "/cam", None), "{offer}");
        let answer = head(&response(&read), Expect::Response);
        assert_eq!(answer.header("Sec-WebSocket-Protocol"), taken);
        check_response(&answer, "dGhlIHNhbXBsZSBub25jZQ==").unwrap();
    }
    assert_eq!(upgrade("Sec-WebSocket-Protocol: chat\r\n"), Err(UpgradeError::Protocol));
}

#[test]
fn the_origin_of_a_browser_is_reported() {
    assert_eq!(upgrade("Origin: http://evil.example\r\n").unwrap().origin.as_deref(), Some("http://evil.example"));
}

#[test]
fn what_is_not_a_version_13_get_is_refused() {
    let key = "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
    let base = "Connection: Upgrade\r\nUpgrade: websocket\r\n";
    for (text, error) in [
        (format!("POST / HTTP/1.1\r\n{base}Sec-WebSocket-Version: 13\r\n{key}\r\n"), UpgradeError::Request),
        (format!("GET / HTTP/1.0\r\n{base}Sec-WebSocket-Version: 13\r\n{key}\r\n"), UpgradeError::Request),
        (
            format!("GET / HTTP/1.1\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n{key}\r\n"),
            UpgradeError::Request,
        ),
        (format!("GET / HTTP/1.1\r\n{base}Sec-WebSocket-Version: 8\r\n{key}\r\n"), UpgradeError::Version),
        (format!("GET / HTTP/1.1\r\n{base}Sec-WebSocket-Version: 13\r\n\r\n"), UpgradeError::Key),
        (format!("GET / HTTP/1.1\r\n{base}Sec-WebSocket-Version: 13\r\n{key}{key}\r\n"), UpgradeError::Key),
        (
            format!("GET / HTTP/1.1\r\n{base}Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: c2hvcnQ=\r\n\r\n"),
            UpgradeError::Key,
        ),
    ] {
        assert_eq!(read_upgrade(&head(text.as_bytes(), Expect::Request)), Err(error), "{text}");
    }
}

#[test]
fn a_client_request_is_read_by_the_server_side() {
    let key = key([3; 16]);
    let request = ClientRequest {
        host: "cam:80",
        target: "/rtspoverwebsocket?x=1",
        key: &key,
        protocol: PROTOCOL_BINARY,
        authorization: Some("Basic dXNlcjpwdw=="),
        user_agent: "oxrtc",
    };
    let bytes = request.write().unwrap();
    let read = head(&bytes, Expect::Request);
    assert_eq!(read.header("Authorization"), Some("Basic dXNlcjpwdw=="));
    assert_eq!(read_upgrade(&read).unwrap().accept, accept(&key));
}

#[test]
fn a_value_cannot_add_a_header() {
    let request = ClientRequest {
        host: "a\r\nX: y",
        target: "/",
        key: "k",
        protocol: "binary",
        authorization: None,
        user_agent: "o",
    };
    assert_eq!(request.write(), Err(UpgradeError::Value));
    let request = ClientRequest { host: "a", target: "/ HTTP/1.1", ..request };
    assert_eq!(request.write(), Err(UpgradeError::Value));
}

#[test]
fn a_refusal_and_a_wrong_accept_are_told_apart() {
    let refused = head(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n", Expect::Response);
    assert_eq!(check_response(&refused, "k"), Err(UpgradeError::Status(400)));
    let wrong = head(b"HTTP/1.1 101 S\r\nSec-WebSocket-Accept: nope\r\n\r\n", Expect::Response);
    assert_eq!(check_response(&wrong, "k"), Err(UpgradeError::Accept));
}
