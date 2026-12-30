//! What the WHIP tests of the binary share: an oxrtc with a credential and one
//! publisher stream, the str0m camera of `crates/webrtc/tests`, and the
//! requests a WHIP client makes.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use str0m::RtcConfig;
use str0m::format::Codec as RtcCodec;
use str0m::media::MediaKind as RtcKind;

use crate::common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use crate::common::{Oxrtc, Reply, Request, remove_dir, temp_dir};
use crate::publisher::{OfferedPeer, Unit, annex_b, offerer};

/// The publisher stream every test's file declares.
pub const STREAM: &str = "cam";

pub struct Server {
    pub oxrtc: Oxrtc,
    pub api: SocketAddr,
    dir: PathBuf,
}

impl Server {
    /// The binary on free loopback ports with the publisher stream [`STREAM`].
    pub async fn start() -> Self {
        Self::start_with("", "", 0).await
    }

    /// [`Self::start`] with more lines of the `api:` and `webrtc:` sections
    /// (indented) and `spare` more publisher streams, `p0` and on.
    pub async fn start_with(api_lines: &str, webrtc: &str, spare: usize) -> Self {
        let ports = Ports::free();
        let dir = temp_dir("whip");
        let config = dir.join("oxrtc.yaml");
        let spares: String = (0..spare).map(|n| format!("  p{n}:\n")).collect();
        let text = format!(
            "api:\n  listen: \"127.0.0.1:{}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n{api_lines}\
             rtsp:\n  listen: \"127.0.0.1:{}\"\n\
             webrtc:\n  listen: \"127.0.0.1:{}\"\n  candidates: []\n{webrtc}\
             streams:\n  {STREAM}:\n{spares}",
            ports.api, ports.rtsp, ports.webrtc
        );
        std::fs::write(&config, text).unwrap();
        let oxrtc = Oxrtc::start(&config);
        let api = ports.api();
        wait_healthy(api).await;
        Self { oxrtc, api, dir }
    }

    /// Ends the binary and removes its directory.
    pub async fn stop(mut self) {
        let _ = self.oxrtc.child.kill().await;
        remove_dir(&self.dir).await;
    }

    /// A request with the API's credential.
    pub async fn send(&self, method: &str, target: &str, body: Option<(&str, &[u8])>) -> Reply {
        let mut request = Request::new(method, target).auth(API_USER, API_PASS);
        if let Some((content_type, bytes)) = body {
            request = request.body(content_type, bytes);
        }
        request.send(self.api).await
    }

    /// `POST /cam/whip` of `offer`.
    pub async fn post_offer(&self, offer: &str) -> Reply {
        self.post_to(STREAM, offer).await
    }

    /// `POST /<stream>/whip` of `offer`.
    pub async fn post_to(&self, stream: &str, offer: &str) -> Reply {
        self.send("POST", &format!("/{stream}/whip"), Some(("application/sdp", offer.as_bytes()))).await
    }

    /// A camera that publishes into [`STREAM`], or the refusal it got.
    pub async fn publish(&self) -> Result<Camera, Reply> {
        let offered = offerer(camera_config(), &[RtcKind::Video]).await;
        let reply = self.post_offer(&offered.sdp).await;
        if reply.status != 201 {
            return Err(reply);
        }
        let location = reply.header("location").expect("a Location").to_owned();
        let peer = offered.answered(&reply.text()).unwrap();
        Ok(Camera { peer, location })
    }

    /// The stream's entry in `GET /api/streams`.
    pub async fn listing(&self) -> serde_json::Value {
        let reply = self.send("GET", "/api/streams", None).await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        reply.json()[STREAM].clone()
    }
}

pub struct Camera {
    pub peer: OfferedPeer,
    pub location: String,
}

pub fn camera_config() -> RtcConfig {
    RtcConfig::new().clear_codecs().enable_h264(true).enable_opus(true, false)
}

/// One group of 25 pictures at 25 a second, from the picture number `first`:
/// H.264 the server forwards and never decodes, a keyframe with its parameter
/// sets first.
pub fn gop(first: u64) -> Vec<Unit> {
    const SPS: &[u8] = &[0x67, 0x42, 0xc0, 0x1e, 0xd9, 0x00, 0xa0, 0x47, 0xfe, 0xc8];
    const PPS: &[u8] = &[0x68, 0xce, 0x3c, 0x80];
    (0..25u64)
        .map(|n| {
            let key = n == 0;
            let size = if key { 3000 } else { 400 };
            let mut nal = vec![if key { 0x65 } else { 0x41 }, 0x88];
            nal.extend(std::iter::repeat_n(n as u8, size));
            let mut avcc = u32::try_from(nal.len()).unwrap().to_be_bytes().to_vec();
            avcc.extend_from_slice(&nal);
            Unit {
                line: 0,
                codec: RtcCodec::H264,
                data: annex_b(&avcc, key.then_some((SPS, PPS))),
                time: (first + n) * 3600,
                at: Duration::from_millis(n * 40),
            }
        })
        .collect()
}

/// Sends pictures from `peer` until the returned handle is aborted.
pub fn keep_sending(peer: OfferedPeer) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut first = 0;
        loop {
            // The session may have been ended by the test.
            peer.try_send(gop(first)).await;
            first += 25;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
}

/// Waits until the stream's listing holds `wanted`, for at most `within`.
pub async fn until_listed(server: &Server, within: Duration, wanted: impl Fn(&serde_json::Value) -> bool) {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let entry = server.listing().await;
        if wanted(&entry) {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "the listing never got there: {entry}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
