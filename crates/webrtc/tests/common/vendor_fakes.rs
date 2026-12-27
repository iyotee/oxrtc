//! The two vendor endpoints no PC has (F29 WH3), written from go2rtc's clients and Milestone's own
//! sample with a real WebRTC peer behind each envelope:
//!
//! - a Creality printer: an HTTP translator in front of go2rtc 1.9.15's WHEP server (base64 JSON
//!   in, base64 JSON out, the pion quirk of the printer's firmware injected into the answer);
//! - Milestone XProtect's gateway: a login, a session whose offer is made by a str0m camera that
//!   sends a real FFmpeg clip once it is answered, the candidate endpoints, the token `PATCH`
//!   and a `DELETE`.
//!
//! The scripted HTTP server is the one the unit tests use ([`whep_fake`]), included by path rather
//! than written twice.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use serde_json::{Value, json};
use str0m::media::MediaKind as RtcKind;

use super::publisher::{OfferedPeer, Offerer, offerer};
use super::whipkit::camera;

#[path = "../../src/source/whep_fake.rs"]
pub mod whep_fake;

pub use whep_fake::{Reply, Seen, Server, serve};

/// A blocking `POST` to a local server, `HTTP/1.0` so that the server ends the body by closing.
pub fn blocking_post(port: u16, path: &str, content_type: &str, body: &[u8]) -> (u16, Vec<u8>) {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    let head = format!(
        "POST {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).ok();
    let split = response.windows(4).position(|w| w == b"\r\n\r\n").expect("a response head");
    let status = String::from_utf8_lossy(&response[..split]).split(' ').nth(1).unwrap().parse().unwrap();
    (status, response[split + 4..].to_vec())
}

/// The payload type of the codec the printer lists first and nobody offered: the highest dynamic one
/// the answer does not use (go2rtc's own answer uses 102, 108, 127 and 114 for its H.264 profiles).
fn quirk_pt(answer: &str) -> u8 {
    (96..=126u8).rev().find(|pt| !answer.contains(&format!("a=rtpmap:{pt} "))).expect("a free payload type")
}

/// The answer of a WHEP server with the quirk of a Creality printer's firmware: a first payload type
/// the offer never carried, listed twice over (an `rtpmap` and an `x-google` `fmtp`), and a second
/// `fmtp` of the real codec with `x-google` keys, which a strict parser refuses.
pub fn with_printers_quirk(answer: &str) -> String {
    let mut out = String::new();
    let mut h264 = None::<String>;
    for line in answer.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix("a=rtpmap:")
            && rest.contains("H264/90000")
            && h264.is_none()
        {
            h264 = rest.split(' ').next().map(str::to_owned);
        }
    }
    let h264 = h264.expect("an H.264 payload type in the answer");
    let quirk = quirk_pt(answer);
    let mut in_video = false;
    for line in answer.split_inclusive('\n') {
        if line.starts_with("m=") {
            in_video = line.starts_with("m=video");
            if in_video {
                let bare = line.trim_end();
                let (head, formats) = bare.split_at(bare.find("SAVPF").map_or(0, |n| n + "SAVPF".len()));
                out.push_str(&format!("{head} {quirk}{formats}\r\n"));
                out.push_str(&format!("a=rtpmap:{quirk} VP8/90000\r\na=fmtp:{quirk} x-google-start-bitrate=800\r\n"));
                continue;
            }
        }
        out.push_str(line);
        if in_video && line.starts_with(&format!("a=fmtp:{h264} ")) {
            out.push_str(&format!("a=fmtp:{h264} x-google-min-bitrate=300\r\n"));
        }
    }
    out
}

/// A Creality printer in front of the WHEP server of go2rtc on `upstream` (its `cam` stream). The
/// counter says how many offers it took.
pub async fn printer(upstream: u16) -> (Server, Arc<AtomicUsize>) {
    let offers = Arc::new(AtomicUsize::new(0));
    let counted = offers.clone();
    let server = serve(move |seen: &Seen| {
        if seen.method != "POST" {
            return Reply::status(405);
        }
        counted.fetch_add(1, Ordering::SeqCst);
        let json = base64::engine::general_purpose::STANDARD.decode(seen.body.trim()).expect("a base64 offer");
        let envelope: Value = serde_json::from_slice(&json).expect("a JSON offer");
        assert_eq!(envelope["type"], "offer");
        let sdp = envelope["sdp"].as_str().expect("an sdp").to_owned();
        let (status, answer) = blocking_post(upstream, "/api/webrtc?src=cam", "application/sdp", sdp.as_bytes());
        if status != 200 && status != 201 {
            return Reply::status(502);
        }
        let answer = with_printers_quirk(&String::from_utf8(answer).unwrap());
        let reply = json!({ "type": "answer", "sdp": answer }).to_string();
        Reply::status(200).body(base64::engine::general_purpose::STANDARD.encode(reply).as_bytes())
    })
    .await;
    (server, offers)
}

/// An XProtect gateway whose one camera offers a real clip.
pub struct Xprotect {
    pub server: Server,
    /// The camera, once the gateway has been given its answer.
    pub camera: Arc<Mutex<Option<OfferedPeer>>>,
    /// The tokens the gateway issued, in order.
    pub tokens: Arc<AtomicUsize>,
}

/// A gateway that accepts `user` and `password`. `expires_in` is what its tokens live for, in seconds.
pub async fn xprotect(user: &'static str, password: &'static str, expires_in: u64) -> Xprotect {
    let offering: Arc<Mutex<Option<Offerer>>> =
        Arc::new(Mutex::new(Some(offerer(camera(), &[RtcKind::Video, RtcKind::Audio]).await)));
    let sdp = offering.lock().unwrap().as_ref().unwrap().sdp.clone();
    let slot = Arc::new(Mutex::new(None::<OfferedPeer>));
    let (given, tokens) = (slot.clone(), Arc::new(AtomicUsize::new(0)));
    let issued = tokens.clone();
    let server = serve(move |seen: &Seen| {
        let bearer_ok = seen.headers.get("authorization").is_some_and(|a| a.starts_with("Bearer tok-"));
        match (seen.method.as_str(), seen.path.as_str()) {
            ("POST", "/api/IDP/connect/token") => {
                let form: std::collections::HashMap<String, String> =
                    url::form_urlencoded::parse(seen.body.as_bytes()).into_owned().collect();
                let ok = form.get("client_id").map(String::as_str) == Some("GrantValidatorClient")
                    && form.get("grant_type").map(String::as_str) == Some("password")
                    && form.get("username").map(String::as_str) == Some(user)
                    && form.get("password").map(String::as_str) == Some(password);
                if !ok {
                    return Reply::status(400).body(br#"{"error":"invalid_grant"}"#);
                }
                let n = issued.fetch_add(1, Ordering::SeqCst) + 1;
                Reply::status(200).body(
                    json!({ "access_token": format!("tok-{n}"), "expires_in": expires_in }).to_string().as_bytes(),
                )
            }
            _ if !bearer_ok => Reply::status(401),
            ("POST", "/api/REST/v1/WebRTC/Session") => {
                let offer = json!({ "type": "offer", "sdp": sdp }).to_string();
                Reply::status(200).body(json!({ "sessionId": "sess-1", "offerSDP": offer }).to_string().as_bytes())
            }
            ("PATCH", "/api/REST/v1/WebRTC/Session/sess-1") => {
                let body: Value = serde_json::from_str(&seen.body).unwrap();
                let Some(answer) = body.get("answerSDP").and_then(Value::as_str) else {
                    return Reply::status(200).body(b"{}");
                };
                let answer: Value = serde_json::from_str(answer).unwrap();
                let Some(offering) = offering.lock().unwrap().take() else { return Reply::status(409) };
                match offering.answered(answer["sdp"].as_str().unwrap()) {
                    Ok(peer) => {
                        *given.lock().unwrap() = Some(peer);
                        Reply::status(200).body(b"{}")
                    }
                    Err(_) => Reply::status(400),
                }
            }
            ("GET", "/api/REST/v1/WebRTC/IceCandidates/sess-1") => Reply::status(200).body(br#"{"candidates":[]}"#),
            ("POST", "/api/REST/v1/WebRTC/IceCandidates/sess-1") => Reply::status(200),
            ("DELETE", "/api/REST/v1/WebRTC/Session/sess-1") => Reply::status(204),
            _ => Reply::status(404),
        }
    })
    .await;
    Xprotect { server, camera: slot, tokens }
}
