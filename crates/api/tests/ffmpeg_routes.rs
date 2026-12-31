//! The FFmpeg routes over a stand-in for the binary's probes (F16 FFAPI1,
//! FFAPI2): go2rtc's shape and its `404 no sources`, the gate that names the
//! key, the bounds on a caller (one probe at a time, a refresh every ten
//! seconds, a deadline), what is cleaned, and the permissions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::{
    FfmpegAllow, FfmpegFilters, FfmpegInputs, FfmpegProbes, FfmpegProcesses, FfmpegSummary, Listing, ProbeError,
};
use oxrtc_core::BoxFuture;
use serde_json::json;
use tokio::sync::Notify;

/// Planted where no answer may show it.
const PASSWORD: &str = "planted-device-password";

type Rows = Result<Vec<Listing>, ProbeError>;

#[derive(Default)]
struct Fake {
    devices: Mutex<Option<Rows>>,
    hardware: Mutex<Option<Rows>>,
    files: Mutex<Option<Rows>>,
    /// The hardware probe waits for this before it answers.
    hold: Mutex<Option<Arc<Notify>>>,
    /// The hardware probe never answers.
    hang: Mutex<bool>,
    refreshes: Mutex<Vec<bool>>,
}

fn row(name: &str, info: &str, url: &str) -> Listing {
    Listing { name: name.to_owned(), info: info.to_owned(), url: url.to_owned() }
}

impl Fake {
    fn with(devices: Rows, hardware: Rows, files: Rows) -> Arc<Self> {
        Arc::new(Self {
            devices: Mutex::new(Some(devices)),
            hardware: Mutex::new(Some(hardware)),
            files: Mutex::new(Some(files)),
            ..Self::default()
        })
    }
}

impl FfmpegProbes for Fake {
    fn devices(&self) -> BoxFuture<'static, Rows> {
        let rows = self.devices.lock().unwrap().clone().unwrap_or(Ok(Vec::new()));
        Box::pin(async move { rows })
    }

    fn hardware(&self, refresh: bool) -> BoxFuture<'static, Rows> {
        self.refreshes.lock().unwrap().push(refresh);
        let rows = self.hardware.lock().unwrap().clone().unwrap_or(Ok(Vec::new()));
        let hold = self.hold.lock().unwrap().clone();
        let hang = *self.hang.lock().unwrap();
        Box::pin(async move {
            if hang {
                std::future::pending::<()>().await;
            }
            if let Some(hold) = hold {
                hold.notified().await;
            }
            rows
        })
    }

    fn files(&self) -> BoxFuture<'static, Rows> {
        let rows = self.files.lock().unwrap().clone().unwrap_or(Ok(Vec::new()));
        Box::pin(async move { rows })
    }

    fn summary(&self) -> BoxFuture<'static, FfmpegSummary> {
        Box::pin(async {
            FfmpegSummary {
                version: Some("8.0.1-essentials_build".to_owned()),
                libavformat: Some("62.3".to_owned()),
                encoders: vec!["libx264".to_owned(), "h264_nvenc".to_owned()],
                filters: FfmpegFilters { drawtext: true, flite: false, lavfi: true },
                indevs: vec!["dshow".to_owned(), "lavfi".to_owned()],
                allow: FfmpegAllow { files: 2, devices: true, screen: false, listen: false },
                processes: FfmpegProcesses { running: 1, max: 64 },
                hardware: "off".to_owned(),
                inputs: FfmpegInputs { files: true, test_pattern: false, drawtext: false },
            }
        })
    }
}

fn api_with(fake: &Arc<Fake>) -> Api {
    let fake = fake.clone();
    Api::build(move |s| s.with_ffmpeg(fake))
}

const LISTS: [&str; 3] = ["/api/ffmpeg/devices", "/api/ffmpeg/hardware", "/api/ffmpeg/files"];

#[tokio::test]
async fn without_probes_every_route_is_not_implemented() {
    let api = Api::new();
    for uri in ["/api/ffmpeg", LISTS[0], LISTS[1], LISTS[2]] {
        let reply = api.call(Method::GET, uri).await;
        assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED, "{uri}: {}", reply.text());
    }
}

#[tokio::test]
async fn a_listing_is_go2rtcs_shape() {
    let devices = vec![
        row("USB Camera", "video=USB Camera", "ffmpeg:device?video=USB%20Camera"),
        row("Microphone", "audio=Microphone", "ffmpeg:device?audio=Microphone"),
    ];
    let hardware = vec![row("OK", "", "ffmpeg:...#video=h264#hardware=cuda")];
    let files = vec![row("clip.mp4", "12.3 MiB, 2026-11-30 14:02", "ffmpeg:/media/clip.mp4")];
    let api = api_with(&Fake::with(Ok(devices), Ok(hardware), Ok(files)));
    let reply = api.call(Method::GET, LISTS[0]).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    assert_eq!(reply.content_type(), "application/json");
    assert_eq!(reply.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    assert_eq!(
        reply.json(),
        json!({"sources": [
            {"name": "USB Camera", "info": "video=USB Camera", "url": "ffmpeg:device?video=USB%20Camera"},
            {"name": "Microphone", "info": "audio=Microphone", "url": "ffmpeg:device?audio=Microphone"}]})
    );
    let reply = api.call(Method::GET, LISTS[1]).await;
    assert_eq!(reply.json()["sources"][0]["url"], "ffmpeg:...#video=h264#hardware=cuda");
    let reply = api.call(Method::GET, LISTS[2]).await;
    assert_eq!(reply.json()["sources"][0]["info"], "12.3 MiB, 2026-11-30 14:02");
}

#[tokio::test]
async fn an_empty_listing_is_go2rtcs_404_in_plain_text() {
    let api = api_with(&Fake::with(Ok(Vec::new()), Ok(Vec::new()), Ok(Vec::new())));
    for uri in LISTS {
        let reply = api.call(Method::GET, uri).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(reply.text(), "no sources");
    }
}

#[tokio::test]
async fn what_the_file_does_not_allow_is_a_403_naming_the_key() {
    let off = |key| Err(ProbeError::Disabled(key));
    let api = api_with(&Fake::with(off("ffmpeg.allow_devices: true"), Ok(Vec::new()), off("ffmpeg.allow_files")));
    let reply = api.call(Method::GET, LISTS[0]).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(reply.text(), "disabled by configuration: set ffmpeg.allow_devices: true in the file");
    let reply = api.call(Method::GET, LISTS[2]).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(reply.text().contains("ffmpeg.allow_files"), "{}", reply.text());
}

#[tokio::test]
async fn what_a_backend_says_is_cleaned_and_bounded() {
    let mut rows = vec![row(
        "Cam\u{7}\u{1b}[31m",
        &format!("rtsp://admin:{PASSWORD}@10.0.0.2/x"),
        &format!("ffmpeg:rtsp://admin:{PASSWORD}@10.0.0.2/x"),
    )];
    rows.extend((0..2000).map(|n| row(&format!("f{n}"), "", "ffmpeg:/m/f.mp4")));
    let api = api_with(&Fake::with(Ok(rows), Ok(Vec::new()), Err(ProbeError::Internal(format!("open {PASSWORD}")))));
    let reply = api.call(Method::GET, LISTS[0]).await;
    let doc = reply.json();
    assert_eq!(doc["sources"].as_array().unwrap().len(), 1000, "the answer is bounded");
    assert!(!reply.text().contains(PASSWORD), "{}", reply.text());
    assert_eq!(doc["sources"][0]["name"], "Cam[31m", "control characters are gone");
    let reply = api.call(Method::GET, LISTS[2]).await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn a_second_caller_of_a_running_probe_is_told_to_wait() {
    let fake =
        Fake::with(Ok(Vec::new()), Ok(vec![row("OK", "", "ffmpeg:...#video=h264#hardware=cuda")]), Ok(Vec::new()));
    let hold = Arc::new(Notify::new());
    *fake.hold.lock().unwrap() = Some(hold.clone());
    let api = Arc::new(api_with(&fake));
    let first = {
        let api = api.clone();
        tokio::spawn(async move { api.call(Method::GET, LISTS[1]).await })
    };
    while fake.refreshes.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    let busy = api.call(Method::GET, LISTS[1]).await;
    assert_eq!(busy.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(busy.text(), "a probe is running, try again");
    assert!(busy.headers.get(header::RETRY_AFTER).is_some());
    // The other routes are not held by it.
    assert_eq!(api.call(Method::GET, "/api/ffmpeg").await.status, StatusCode::OK);
    hold.notify_one();
    assert_eq!(first.await.unwrap().status, StatusCode::OK);
    *fake.hold.lock().unwrap() = None;
    assert_eq!(api.call(Method::GET, LISTS[1]).await.status, StatusCode::OK, "the seat is free again");
}

#[tokio::test]
async fn a_refresh_makes_a_probe_at_most_every_ten_seconds() {
    let fake = Fake::with(Ok(Vec::new()), Ok(vec![row("OK", "", "ffmpeg:...")]), Ok(Vec::new()));
    let api = api_with(&fake);
    for uri in ["/api/ffmpeg/hardware", "/api/ffmpeg/hardware?refresh=1", "/api/ffmpeg/hardware?refresh=1"] {
        assert_eq!(api.call(Method::GET, uri).await.status, StatusCode::OK);
    }
    assert_eq!(*fake.refreshes.lock().unwrap(), [false, true, false], "the second refresh reads the last answer");
}

#[tokio::test(start_paused = true)]
async fn a_probe_that_never_answers_is_a_504_and_frees_its_seat() {
    let fake = Fake::with(Ok(Vec::new()), Ok(Vec::new()), Ok(Vec::new()));
    *fake.hang.lock().unwrap() = true;
    let api = api_with(&fake);
    let reply = api.call(Method::GET, LISTS[1]).await;
    assert_eq!(reply.status, StatusCode::GATEWAY_TIMEOUT, "{}", reply.text());
    *fake.hang.lock().unwrap() = false;
    assert_eq!(api.call(Method::GET, LISTS[1]).await.status, StatusCode::NOT_FOUND, "an empty list, not a 503");
}

#[tokio::test]
async fn the_summary_says_what_this_ffmpeg_is() {
    let api = api_with(&Fake::with(Ok(Vec::new()), Ok(Vec::new()), Ok(Vec::new())));
    let reply = api.call(Method::GET, "/api/ffmpeg").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    assert_eq!(
        reply.json(),
        json!({
            "version": "8.0.1-essentials_build",
            "libavformat": "62.3",
            "encoders": ["libx264", "h264_nvenc"],
            "filters": {"drawtext": true, "flite": false, "lavfi": true},
            "indevs": ["dshow", "lavfi"],
            "allow": {"files": 2, "devices": true, "screen": false, "listen": false},
            "processes": {"running": 1, "max": 64},
            "hardware": "off",
            "inputs": {"files": true, "virtual": false, "drawtext": false}
        })
    );
}

#[tokio::test]
async fn no_route_answers_without_a_credential() {
    let api = api_with(&Fake::with(Ok(Vec::new()), Ok(Vec::new()), Ok(Vec::new())));
    for uri in ["/api/ffmpeg", LISTS[0], LISTS[1], LISTS[2]] {
        let reply = api.send(Method::GET, uri, Vec::new(), None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{uri}");
        let reply = api.send(Method::GET, uri, Vec::new(), Some(&basic(USER, "wrong"))).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{uri} with a wrong password");
    }
}
