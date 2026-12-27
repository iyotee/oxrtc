//! `GET /api/v1/diagnostics` on the real router (F21D4): the support bundle is
//! a zip that opens, holds what a bug report needs, is refused to a caller who
//! may not read the configuration, is bounded, and holds no secret: a test
//! plants one in every place the server keeps one and looks for it everywhere.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::http::{Method, StatusCode, header};
use common::*;
use oxrtc_api::config::{Effective, EffectiveView, Permissions, Provenance};
use oxrtc_api::{FfmpegProbes, FfmpegSummary, Listing, LogRing, ProbeError, ProcessProbe, ThreadRow};
use oxrtc_core::{BoxFuture, Codec};
use tokio::sync::Notify;

const CONFIG: &str = "\
api:
  listen: 127.0.0.1:1984
  username: planted-user-zq
  password: planted-api-password-zq
  token: planted-api-token-zq
streams:
  cam1: rtsp://camuser-zq:planted-rtsp-pass-zq@192.168.1.50/live
webrtc:
  ice_servers:
    - urls: turn:turn.example.com:3478
      username: planted-turn-user-zq
      credential: planted-turn-cred-zq
metrics:
  username: planted-scrape-user-zq
  token: planted-scrape-token-zq
";

/// Every string the test planted: none may be in the bundle.
const PLANTED: &[&str] = &[
    "planted-user-zq",
    "planted-api-password-zq",
    "planted-api-token-zq",
    "camuser-zq",
    "planted-rtsp-pass-zq",
    "planted-turn-user-zq",
    "planted-turn-cred-zq",
    "planted-scrape-user-zq",
    "planted-scrape-token-zq",
];

#[derive(Debug)]
struct Process;

impl ProcessProbe for Process {
    fn resident_bytes(&self) -> Option<u64> {
        Some(1)
    }
    fn threads(&self) -> Option<Vec<(String, u64)>> {
        None
    }
    fn thread_table(&self) -> Option<Vec<ThreadRow>> {
        Some(vec![ThreadRow { id: 1, name: "main".into(), cpu_seconds: Some(0.5) }])
    }
}

fn effective() -> EffectiveView {
    let tree: serde_norway::Value = serde_norway::from_str(CONFIG).unwrap();
    EffectiveView::new(Effective::new(&tree, &Provenance::of(&tree, 1), vec!["oxrtc.yaml".into()]))
}

/// The server knows its secrets, as the binary tells it after loading the file.
fn register_secrets() {
    for secret in PLANTED.iter().filter(|s| s.contains("pass") || s.contains("token") || s.contains("cred")) {
        std::mem::forget(oxrtc_core::secret_values::register(secret));
    }
}

fn api(config_read: bool) -> Api {
    register_secrets();
    let logs = Arc::new(LogRing::new(1 << 20));
    for line in [
        "INFO api: listen 127.0.0.1:1984",
        "WARN login failed for planted-user-zq",
        "INFO rtsp: source rtsp://camuser-zq:planted-rtsp-pass-zq@192.168.1.50/live ready",
        "ERROR webrtc: turn credential planted-turn-cred-zq refused, token=planted-api-token-zq",
    ] {
        logs.push(line);
    }
    Api::build(move |s| {
        with_metrics_page(s)
            .with_effective(effective())
            .with_logs(logs)
            .with_process(Arc::new(Process))
            .with_permissions(Permissions { config_read, ..Permissions::default() })
    })
}

/// A reader of the stored entries `Zip` writes, through the central directory.
fn unzip(archive: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let u16_at = |at: usize| usize::from(u16::from_le_bytes([archive[at], archive[at + 1]]));
    let u32_at =
        |at: usize| u32::from_le_bytes([archive[at], archive[at + 1], archive[at + 2], archive[at + 3]]) as usize;
    let end = archive.len() - 22;
    assert_eq!(u32_at(end), 0x0605_4b50, "an end record");
    let (count, mut at) = (u16_at(end + 10), u32_at(end + 16));
    let mut files = BTreeMap::new();
    for _ in 0..count {
        assert_eq!(u32_at(at), 0x0201_4b50);
        let (size, name_len, local) = (u32_at(at + 24), u16_at(at + 28), u32_at(at + 42));
        let name = String::from_utf8(archive[at + 46..at + 46 + name_len].to_vec()).unwrap();
        let data_at = local + 30 + u16_at(local + 26);
        files.insert(name, archive[data_at..data_at + size].to_vec());
        at += 46 + name_len;
    }
    files
}

async fn bundle(api: &Api, query: &str) -> (Reply, BTreeMap<String, String>) {
    let reply = api.call(Method::GET, &format!("/api/v1/diagnostics{query}")).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.text());
    let files = unzip(&reply.body).into_iter().map(|(n, d)| (n, String::from_utf8_lossy(&d).into_owned())).collect();
    (reply, files)
}

#[tokio::test]
async fn the_bundle_is_refused_to_a_caller_who_may_not_read_the_configuration() {
    let api = api(false);
    let open = api.send(Method::GET, "/api/v1/diagnostics", Vec::new(), None).await;
    assert_eq!(open.status, StatusCode::UNAUTHORIZED);
    let refused = api.call(Method::GET, "/api/v1/diagnostics").await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(refused.text().contains("allow_config_read"), "{}", refused.text());
    assert_eq!(api.call(Method::POST, "/api/v1/diagnostics").await.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn the_bundle_is_a_zip_with_what_a_bug_report_needs() {
    let api = api(true);
    api.factory.add("cam", Script::video(Codec::H264, 10));
    api.hub.upsert("cam", &["fake:cam"]).unwrap();
    let (reply, files) = bundle(&api, "").await;
    assert_eq!(reply.content_type(), "application/zip");
    assert_eq!(reply.headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
    let disposition = reply.headers.get(header::CONTENT_DISPOSITION).unwrap().to_str().unwrap();
    assert!(disposition.starts_with("attachment; filename=\"oxrtc-diagnostics-") && disposition.ends_with(".zip\""));
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    for expected in [
        "README.txt",
        "config-changes.json",
        "config.yaml",
        "limits.json",
        "listeners.json",
        "log.txt",
        "metrics.txt",
        "panics.txt",
        "sessions.txt",
        "stack.txt",
        "versions.txt",
    ] {
        assert!(names.contains(&expected), "{expected} in {names:?}");
    }
    assert!(files["versions.txt"].contains("oxrtc 1.2.3-test"), "{}", files["versions.txt"]);
    assert!(files["versions.txt"].contains("rustc rustc 1."), "{}", files["versions.txt"]);
    assert!(files["versions.txt"].contains("cpus "), "{}", files["versions.txt"]);
    assert!(
        files["config.yaml"].contains("listen: 127.0.0.1:1984  # source 1: oxrtc.yaml"),
        "{}",
        files["config.yaml"]
    );
    assert!(files["stack.txt"].lines().last().unwrap().starts_with("Total: "), "{}", files["stack.txt"]);
    assert!(files["stack.txt"].contains("cam sources 1"), "{}", files["stack.txt"]);
    assert!(files["log.txt"].contains("INFO api: listen 127.0.0.1:1984"), "{}", files["log.txt"]);
    assert!(files["limits.json"].contains("\"streams\""), "{}", files["limits.json"]);
    assert!(files["listeners.json"].contains("websocket"), "{}", files["listeners.json"]);
    assert!(files["metrics.txt"].contains("oxrtc_"), "{}", files["metrics.txt"]);
    assert!(files["panics.txt"].starts_with("panics "), "{}", files["panics.txt"]);
}

#[tokio::test]
async fn no_planted_secret_is_in_any_file_of_the_bundle_or_in_the_stack() {
    let api = api(true);
    api.factory.add("cam", Script::video(Codec::H264, 10));
    api.hub.upsert("cam", &["fake://camuser-zq:planted-rtsp-pass-zq@cam"]).unwrap();
    for query in ["", "?addresses=1"] {
        let (_, files) = bundle(&api, query).await;
        for (name, text) in &files {
            for secret in PLANTED {
                assert!(!text.contains(secret), "{secret} is in {name}{query}:\n{text}");
            }
        }
        // What was there is still there, hidden.
        assert!(files["config.yaml"].contains("***"), "{}", files["config.yaml"]);
        assert!(files["log.txt"].contains("login failed for ***"), "{}", files["log.txt"]);
        assert!(files["log.txt"].contains("rtsp://***@192.168.1.50/live"), "{}", files["log.txt"]);
    }
    let stack = api.call(Method::GET, "/api/stack").await.text();
    for secret in PLANTED {
        assert!(!stack.contains(secret), "{secret} is in the stack:\n{stack}");
    }
}

#[tokio::test]
async fn client_addresses_are_in_the_bundle_only_when_asked() {
    let api = api(true);
    let (_, plain) = bundle(&api, "").await;
    assert!(!plain["sessions.txt"].contains("readers (stream, kind, peer)"));
    assert!(plain["README.txt"].contains("left out"), "{}", plain["README.txt"]);
    let (_, asked) = bundle(&api, "?addresses=1").await;
    assert!(asked["sessions.txt"].contains("readers (stream, kind, peer)"), "{}", asked["sessions.txt"]);
    assert!(asked["README.txt"].contains("included"), "{}", asked["README.txt"]);
}

#[tokio::test]
async fn the_log_is_cut_to_its_last_two_thousand_lines() {
    register_secrets();
    let logs = Arc::new(LogRing::new(1 << 22));
    for n in 0..2500 {
        logs.push(&format!("INFO line number {n}"));
    }
    let api = Api::build(move |s| {
        s.with_effective(effective())
            .with_logs(logs)
            .with_permissions(Permissions { config_read: true, ..Permissions::default() })
    });
    let (_, files) = bundle(&api, "").await;
    let log = &files["log.txt"];
    assert_eq!(log.lines().count(), 2000);
    assert!(
        log.contains("line number 2499") && log.contains("line number 500\n") && !log.contains("line number 499\n")
    );
}

#[tokio::test]
async fn a_server_with_no_log_ring_no_metrics_and_no_effective_configuration_still_gives_a_bundle() {
    let api = Api::build(|s| s.with_permissions(Permissions { config_read: true, ..Permissions::default() }));
    let (_, files) = bundle(&api, "").await;
    assert!(files["log.txt"].contains("keeps no log ring"));
    assert!(files["metrics.txt"].contains("metrics page is off"));
    assert!(files["config.yaml"].contains("no effective configuration"));
}

/// An FFmpeg whose summary waits for the test: a bundle being made.
struct Held(Arc<Notify>);

impl FfmpegProbes for Held {
    fn devices(&self) -> BoxFuture<'static, Result<Vec<Listing>, ProbeError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn hardware(&self, _refresh: bool) -> BoxFuture<'static, Result<Vec<Listing>, ProbeError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn files(&self) -> BoxFuture<'static, Result<Vec<Listing>, ProbeError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn summary(&self) -> BoxFuture<'static, FfmpegSummary> {
        let release = self.0.clone();
        Box::pin(async move {
            release.notified().await;
            FfmpegSummary {
                version: Some("8.0.1-test".into()),
                libavformat: Some("62.3".into()),
                ..FfmpegSummary::default()
            }
        })
    }
}

#[tokio::test]
async fn a_second_bundle_while_one_is_made_is_told_to_wait_and_ffmpeg_is_named() {
    let release = Arc::new(Notify::new());
    let held = release.clone();
    let api = Arc::new(Api::build(move |s| {
        s.with_ffmpeg(Arc::new(Held(held)))
            .with_permissions(Permissions { config_read: true, ..Permissions::default() })
    }));
    let first = {
        let api = api.clone();
        tokio::spawn(async move { api.call(Method::GET, "/api/v1/diagnostics").await })
    };
    // The first is inside the FFmpeg summary, which waits for the test: it holds the turn.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let busy = api.call(Method::GET, "/api/v1/diagnostics").await;
    assert_eq!(busy.status, StatusCode::TOO_MANY_REQUESTS, "a second bundle is refused while the first is made");
    assert_eq!(busy.headers.get(header::RETRY_AFTER).unwrap(), "5");
    release.notify_one();
    let reply = first.await.unwrap();
    assert_eq!(reply.status, StatusCode::OK);
    let files = unzip(&reply.body);
    let versions = String::from_utf8_lossy(&files["versions.txt"]).into_owned();
    assert!(versions.contains("ffmpeg 8.0.1-test") && versions.contains("libavformat 62.3"), "{versions}");
    let again = api.call(Method::GET, "/api/v1/diagnostics").await;
    assert_eq!(again.status, StatusCode::OK, "the turn is given back");
}

#[tokio::test]
async fn the_zip_opens_in_python_when_python_is_there() {
    let api = api(true);
    let reply = api.call(Method::GET, "/api/v1/diagnostics").await;
    let dir = std::env::temp_dir().join(format!("oxrtc-diag-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bundle.zip");
    std::fs::write(&path, &reply.body).unwrap();
    let script =
        "import sys,zipfile; z=zipfile.ZipFile(sys.argv[1]); assert z.testzip() is None; print(len(z.namelist()))";
    let outcome = ["python", "python3"]
        .iter()
        .find_map(|py| std::process::Command::new(py).args(["-c", script]).arg(&path).output().ok());
    let _ = std::fs::remove_dir_all(&dir);
    match outcome {
        Some(out) if out.status.success() => {}
        Some(out) if String::from_utf8_lossy(&out.stderr).contains("not found") => {}
        Some(out) => panic!("python's zipfile refused the bundle: {}", String::from_utf8_lossy(&out.stderr)),
        None => eprintln!("no python: the zip was read by the test's own reader only"),
    }
}
