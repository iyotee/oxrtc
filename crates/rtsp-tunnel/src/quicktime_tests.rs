//! The QuickTime tunnel's requests and answers.

use super::*;
use crate::head::{Expect, parse_head};

fn head(bytes: &[u8], expect: Expect) -> Head {
    parse_head(bytes, expect).unwrap().unwrap().0
}

fn read(text: &str) -> Result<TunnelRequest, QuickTimeError> {
    read_request(&head(text.as_bytes(), Expect::Request))
}

#[test]
fn a_clients_two_requests_are_read_as_a_pair() {
    let cookie = cookie([0xAB; 16]);
    assert_eq!(cookie, "ab".repeat(16));
    let client = ClientTunnel {
        host: "cam:554",
        target: "/stream?x=1",
        cookie: &cookie,
        authorization: Some("Basic dXNlcjpwdw=="),
        user_agent: "oxrtc",
    };
    for half in [Half::Get, Half::Post] {
        let bytes = client.request(half).unwrap();
        let parsed = head(&bytes, Expect::Request);
        assert!(is_tunnel(&parsed));
        assert_eq!(parsed.header("Authorization"), Some("Basic dXNlcjpwdw=="));
        let request = read_request(&parsed).unwrap();
        assert_eq!((request.half, request.cookie.as_str(), request.target.as_str()), (half, &*cookie, "/stream?x=1"));
        assert!(!request.http_1_0);
        let (name, value) = match half {
            Half::Get => ("Accept", MIME),
            Half::Post => ("Content-Type", MIME),
        };
        assert_eq!(parsed.header(name), Some(value));
    }
}

#[test]
fn the_answer_is_mediamtx_s() {
    // Captured from MediaMTX 1.21.3, 2026-12-06.
    assert_eq!(
        response(false),
        b"HTTP/1.1 200 OK\r\nCache-Control: no-cache\r\nConnection: close\r\n\
          Content-Type: application/x-rtsp-tunnelled\r\nPragma: no-cache\r\n\r\n"
    );
    assert!(response(true).starts_with(b"HTTP/1.0 200 OK\r\n"));
    check_response(&head(&response(true), Expect::Response)).unwrap();
}

#[test]
fn a_refused_get_says_the_status() {
    let refused = head(b"HTTP/1.1 401 Unauthorized\r\n\r\n", Expect::Response);
    assert_eq!(check_response(&refused), Err(QuickTimeError::Status(401)));
}

#[test]
fn only_get_and_post_open_a_tunnel() {
    assert_eq!(read("PUT / HTTP/1.1\r\nx-sessioncookie: a\r\n\r\n"), Err(QuickTimeError::Method));
    assert!(!is_tunnel(&head(b"GET / HTTP/1.1\r\n\r\n", Expect::Request)));
}

#[test]
fn the_cookie_is_bounded_and_visible_ascii() {
    let with = |cookie: &str| read(&format!("GET / HTTP/1.1\r\nX-Sessioncookie: {cookie}\r\n\r\n"));
    assert!(with(&"c".repeat(MAX_COOKIE)).is_ok());
    for bad in [&"c".repeat(MAX_COOKIE + 1), "", "a b", "é"] {
        assert_eq!(with(bad), Err(QuickTimeError::Cookie), "{bad:?}");
    }
    assert_eq!(read("GET / HTTP/1.1\r\nx-sessioncookie: a\r\nx-sessioncookie: b\r\n\r\n"), Err(QuickTimeError::Cookie));
    assert_eq!(read("GET / HTTP/1.1\r\n\r\n"), Err(QuickTimeError::Cookie));
}

#[test]
fn a_value_cannot_add_a_header() {
    let client = ClientTunnel { host: "a", target: "/", cookie: "c\r\nX: y", authorization: None, user_agent: "o" };
    assert_eq!(client.request(Half::Get), Err(QuickTimeError::Value));
}

#[test]
fn each_write_is_padded_on_its_own() {
    let mut body = Vec::new();
    write_body(&mut body, b"a");
    write_body(&mut body, b"bc");
    assert_eq!(body, b"YQ==YmM=");
    let mut out = Vec::new();
    crate::Base64Stream::new().decode(&body, &mut out).unwrap();
    assert_eq!(out, b"abc");
}
