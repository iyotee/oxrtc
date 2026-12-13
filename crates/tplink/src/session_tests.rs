//! `Session::open`, `start_preview` and `read_part` against a hand-written
//! mock of a camera's wire side: the 401 Digest challenge, the 200 answer
//! with its Key-Exchange header, and the device-stream parts that follow -
//! encrypted under the same key/IV derivation `session::open` itself
//! computes, so a mismatch here is a mismatch with what a real camera
//! would refuse to decrypt.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::Duration;

use super::*;
use crate::aes_cbc::encrypt_cbc;
use crate::config::{Brand, SessionConfig};

const NONCE: &str = "mocknonce1";
const CHALLENGE: &str = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"IPCamera\", nonce=\"ch4ll3nge\", qop=\"auth\"\r\nContent-Length: 0\r\n\r\n";

fn md5_bytes(input: &str) -> [u8; 16] {
    let digest = Md5::digest(input.as_bytes());
    let mut out = [0u8; 16];
    out.copy_from_slice(digest.as_ref());
    out
}

async fn read_until(stream: &mut TcpStream, pattern: &[u8]) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        if buf.windows(pattern.len()).any(|w| w == pattern) {
            return buf;
        }
        let read = stream.read(&mut chunk).await.expect("the client's request");
        assert!(read > 0, "the client closed before sending {}", String::from_utf8_lossy(pattern));
        buf.extend_from_slice(&chunk[..read]);
    }
}

/// One part, `--device-stream-boundary--`-framed, as a camera's answer
/// carries it.
fn framed_part(content_type: &str, body: &[u8]) -> Vec<u8> {
    let mut out = b"--device-stream-boundary--\r\n".to_vec();
    out.extend_from_slice(format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes());
    out.extend_from_slice(body);
    out
}

/// Plays a camera's side of one authenticated connection: the challenge,
/// then the 200 answer whose `Key-Exchange` header names `nonce`, carrying
/// `extra_parts` (already encrypted by the caller under the key/IV this
/// exchange will derive) as the leftover past its blank line.
async fn play_camera(mut stream: TcpStream, extra_parts: &[u8]) {
    let _first_request = read_until(&mut stream, b"\r\n\r\n").await;
    stream.write_all(CHALLENGE.as_bytes()).await.expect("write the challenge");

    let second_request = read_until(&mut stream, b"\r\n\r\n").await;
    let second_request = String::from_utf8_lossy(&second_request);
    assert!(second_request.contains("Authorization: Digest"), "no answer to the challenge: {second_request}");

    let mut answer = format!(
        "HTTP/1.1 200 OK\r\nKey-Exchange: nonce=\"{NONCE}\"\r\n\
         Content-Type: multipart/mixed; boundary=--device-stream-boundary--\r\nContent-Length: 0\r\n\r\n"
    )
    .into_bytes();
    answer.extend_from_slice(extra_parts);
    stream.write_all(&answer).await.expect("write the 200 answer with its parts");
}

/// `key`, `iv` derived exactly as `session::open` does, for `username`/`password`
/// unchanged by brand (a password already set, so neither derivation
/// rewrites it - see `digest_tests.rs` for the cloud-password and Vigi forms).
fn derive(username: &str, password: &str) -> ([u8; 16], [u8; 16]) {
    let key = md5_bytes(&format!("{NONCE}:{password}"));
    let iv = md5_bytes(&format!("{username}:{NONCE}"));
    (key, iv)
}

/// A config dialing `127.0.0.1:port` as `admin`/`hunter2` (Tapo, password
/// already set so neither derivation rewrites it): what every test here
/// opens a mock camera's listener with.
fn config_for(port: u16) -> SessionConfig {
    let mut config = SessionConfig::new("127.0.0.1", Brand::Tapo, "admin", "hunter2");
    config.port = port;
    config
}

#[tokio::test]
async fn open_authenticates_and_decrypts_the_parts_already_waiting() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind a free port");
    let port = listener.local_addr().unwrap().port();
    let (key, iv) = derive("admin", "hunter2");

    // `session::Session::read_part` decrypts only `video/mp2t` parts; the
    // JSON session answer travels in the clear (`start_preview` reads
    // `part.body` straight into `request::session_id`, with no decrypt).
    let session_json = br#"{"params":{"session_id":"sess-1"}}"#;
    let media = encrypt_cbc(&key, &iv, b"a decrypted MPEG-TS part, 37 bytes!!");
    let mut parts = framed_part("application/json", session_json);
    parts.extend_from_slice(&framed_part("video/mp2t", &media));

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept the client");
        play_camera(stream, &parts).await;
    });

    let config = config_for(port);
    let mut session = open(&config).await.expect("open against the mock camera");

    let session_id = session.start_preview().await.expect("the preview answer");
    assert_eq!(session_id, "sess-1");

    let part = session.read_part().await.expect("the media part");
    assert_eq!(part, b"a decrypted MPEG-TS part, 37 bytes!!");

    server.await.expect("the mock camera task");
}

#[tokio::test]
async fn a_challenge_with_no_scheme_this_client_knows_is_a_protocol_error() {
    // `http_auth::PasswordClient` answers both Digest and Basic (a Tapo/Vigi
    // camera is only ever documented to send Digest, but the client would
    // happily answer a Basic challenge too): a scheme it does not know at
    // all is what actually makes `authorization_header` refuse.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind a free port");
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept the client");
        let _first_request = read_until(&mut stream, b"\r\n\r\n").await;
        stream
            .write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: NTLM realm=\"x\"\r\nContent-Length: 0\r\n\r\n")
            .await
            .expect("write a challenge in no scheme this client answers");
    });

    let config = config_for(port);
    let error = open(&config).await.err().expect("a challenge this client cannot answer");
    assert!(matches!(error, oxrtc_core::SourceError::Protocol(_)), "{error:?}");
    server.await.expect("the mock camera task");
}

#[tokio::test]
async fn a_status_other_than_401_or_200_maps_to_the_right_error_class() {
    for (status, reason) in [(403u16, "Busy"), (404, "Declined"), (418, "Protocol")] {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind a free port");
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept the client");
            let _first_request = read_until(&mut stream, b"\r\n\r\n").await;
            stream
                .write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\n\r\n").as_bytes())
                .await
                .expect("write it");
        });
        let config = config_for(port);
        let error = open(&config).await.err().expect("a non-challenge, non-success status");
        let got = match error {
            oxrtc_core::SourceError::Busy(_) => "Busy",
            oxrtc_core::SourceError::Declined(_) => "Declined",
            oxrtc_core::SourceError::Protocol(_) => "Protocol",
            other => panic!("{other:?}"),
        };
        assert_eq!(got, reason, "status {status}");
        server.await.expect("the mock camera task");
    }
}

#[tokio::test]
async fn an_unreachable_host_is_an_unreachable_error_not_a_timeout_in_a_test() {
    // Port 0 past bind is never listening: a fast, deterministic refusal
    // rather than this test waiting out a real connect timeout.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind a free port to learn one that is free");
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut config = config_for(port);
    config.timeout = Duration::from_secs(2);
    let error = open(&config).await.err().expect("nothing listens on a just-closed port");
    assert!(matches!(error, oxrtc_core::SourceError::Unreachable(_)), "{error:?}");
}
