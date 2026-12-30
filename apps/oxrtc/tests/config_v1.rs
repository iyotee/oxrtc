//! `/api/v1/config/streams` against the built binary (F21G3, D189), on a real
//! file, with a real camera (go2rtc serving FFmpeg's test pattern) and real
//! FFmpeg RTSP readers: a stream created through the API is read by FFmpeg; two
//! writers holding one tag get one `200` and one `412`; a change put back by
//! the history leaves the camera's readers going; a persisted change is in the
//! file and survives a restart while an unpersisted one does not; and the
//! readers of the streams nobody touched never stop. A rollback restarts a bad
//! source's stream once and a source kept by both states not at all, counted on
//! a tap between oxrtc and the camera. Skipped (and passed) when FFmpeg or
//! go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::reader::Reader;
use common::*;
use serde_json::{Value, json};

const BASE: &str = "/api/v1/config/streams";

fn text(ports: &Ports, ffmpeg: &Path, streams: &str) -> String {
    format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n  allow_config_write: true\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         app:\n  watch: false\n\
         ffmpeg:\n  bin: \"{bin}\"\n\
         streams:\n{streams}",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
        bin = ffmpeg.display(),
    )
}

fn spawn(file: &Path) -> std::process::Child {
    std::process::Command::new(env!("CARGO_BIN_EXE_oxrtc"))
        .args(["-c"])
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

struct Run {
    dir: PathBuf,
    ports: Ports,
    child: Option<std::process::Child>,
}

impl Run {
    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn send(
    api: std::net::SocketAddr,
    method: &str,
    target: &str,
    body: Option<&Value>,
    extra: &[(&str, &str)],
) -> Reply {
    let bytes = body.map(|b| serde_json::to_vec(b).unwrap()).unwrap_or_default();
    let mut request = Request::new(method, target).auth(API_USER, API_PASS);
    if body.is_some() {
        request = request.body("application/json", &bytes);
    }
    for (name, value) in extra {
        request = request.header(name, value);
    }
    request.send(api).await
}

fn etag(reply: &Reply) -> String {
    reply.header("etag").expect("an ETag").to_owned()
}

#[tokio::test]
async fn a_stream_is_configured_through_json_with_real_readers_and_survives_a_restart_only_when_persisted() {
    let Some(tools) = Tools::find() else { return skip("ffmpeg, ffprobe or go2rtc is missing") };
    let camera = FakeCamera::start(&tools).await;
    let h264 = camera.url("h264");
    let camera_password = h264.split('@').next().unwrap().rsplit(':').next().unwrap().to_owned();
    let dir = temp_dir("config-v1");
    let ports = Ports::free();
    let file = dir.join("oxrtc.yaml");
    let streams = format!("  cam1: \"{h264}#timeout=10\"\n  cam2: \"{h264}#timeout=10\"\n");
    std::fs::write(&file, text(&ports, &tools.ffmpeg, &streams)).unwrap();
    let mut run = Run { dir, ports, child: Some(spawn(&file)) };
    wait_healthy(run.ports.api()).await;
    let api = run.ports.api();
    let rtsp_port = run.ports.rtsp;
    let rtsp = |name: &str| format!("rtsp://127.0.0.1:{rtsp_port}/{name}");
    let (one, two) = (Reader::start(&tools, &rtsp("cam1")), Reader::start(&tools, &rtsp("cam2")));
    one.advances_within("cam1 before any change", Duration::from_secs(60)).await;
    two.advances_within("cam2 before any change", Duration::from_secs(60)).await;

    // (1) A stream made through the API, persisted, read by FFmpeg.
    let source = format!("{h264}#timeout=10");
    let created =
        send(api, "PUT", &format!("{BASE}/cam3?persist=true"), Some(&json!({"sources": [source]})), &[]).await;
    assert_eq!(created.status, 201, "{}", created.text());
    assert!(!created.text().contains(&camera_password), "a password is never shown: {}", created.text());
    assert_eq!(created.json()["persisted"], true);
    let three = Reader::start(&tools, &rtsp("cam3"));
    three.advances_within("cam3, made through the API", Duration::from_secs(60)).await;
    let memory_only = send(api, "PUT", &format!("{BASE}/mem"), Some(&json!({"sources": [source]})), &[]).await;
    assert_eq!(memory_only.status, 201, "{}", memory_only.text());
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        written.contains("cam3:") && !written.contains("mem:"),
        "only what was persisted is in the file:\n{written}"
    );

    // (2) Two writers, one tag: exactly one 200, one 412 with the winner's tag.
    let tag = etag(&send(api, "GET", &format!("{BASE}/cam3"), None, &[]).await);
    let (path, tag_header) = (format!("{BASE}/cam3"), [("If-Match", tag.as_str())]);
    let (first, second) =
        (json!({"sources": [format!("{h264}#timeout=11")]}), json!({"sources": [format!("{h264}#timeout=12")]}));
    let (a, b) = tokio::join!(
        send(api, "PUT", &path, Some(&first), &tag_header),
        send(api, "PUT", &path, Some(&second), &tag_header),
    );
    let mut statuses = [a.status, b.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 412], "{} / {}", a.text(), b.text());
    let (won, lost) = if a.status == 200 { (&a, &b) } else { (&b, &a) };
    assert_eq!(lost.header("etag"), won.header("etag"), "the refusal carries the winner's tag");
    three.advances_within("cam3 after the race", Duration::from_secs(60)).await;

    // (3) A change of the source (same codecs) and the history puts it back: the
    // reader of the stream stays through both.
    let before = send(api, "GET", &format!("{BASE}/cam3"), None, &[]).await.json()["sources"].clone();
    let changed =
        send(api, "PUT", &format!("{BASE}/cam3"), Some(&json!({"sources": [format!("{h264}#timeout=14")]})), &[]).await;
    assert_eq!(changed.status, 200, "{}", changed.text());
    three.advances_within("cam3 on the changed source", Duration::from_secs(60)).await;
    let history = send(api, "GET", "/api/v1/config/history", None, &[]).await.json();
    let n = history["items"][0]["n"].as_u64().unwrap();
    assert_eq!(history["items"][0]["stream"], "cam3");
    assert!(!history.to_string().contains(&camera_password), "the history shows no password");
    let rolled = send(api, "POST", &format!("/api/v1/config/rollback?to={n}&persist=true"), None, &[]).await;
    assert_eq!(rolled.status, 200, "{}", rolled.text());
    let after = send(api, "GET", &format!("{BASE}/cam3"), None, &[]).await.json()["sources"].clone();
    assert_eq!(before, after, "the rollback put the sources back as they were");
    three.advances_within("cam3 after the rollback", Duration::from_secs(60)).await;

    // The readers of the streams nobody touched never stopped.
    for (name, reader) in [("cam1", &one), ("cam2", &two)] {
        reader.advances_within(name, Duration::from_secs(30)).await;
        assert!(reader.stall() < Duration::from_secs(3), "{name} froze for {:?}", reader.stall());
    }
    drop((one, two, three));

    // (4) A restart: the persisted stream is back, the one kept in memory is
    // not, and the tag of the earlier run is stale.
    let old_tag = etag(&send(api, "GET", &format!("{BASE}/cam3"), None, &[]).await);
    run.stop();
    run.child = Some(spawn(&file));
    wait_healthy(run.ports.api()).await;
    assert_eq!(send(api, "GET", &format!("{BASE}/cam3"), None, &[]).await.status, 200, "cam3 was persisted");
    assert_eq!(send(api, "GET", &format!("{BASE}/mem"), None, &[]).await.status, 404, "mem was not");
    let stale =
        send(api, "PUT", &format!("{BASE}/cam3"), Some(&json!({"sources": [source]})), &[("If-Match", &old_tag)]).await;
    assert_eq!(stale.status, 412, "a tag does not outlive its server: {}", stale.text());
    let again = Reader::start(&tools, &rtsp("cam3"));
    again.advances_within("cam3 after the restart", Duration::from_secs(60)).await;
    drop(again);
    let removed = send(api, "DELETE", &format!("{BASE}/cam3?persist=true"), None, &[]).await;
    assert_eq!(removed.status, 200, "{}", removed.text());
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(!written.contains("cam3"), "a persisted removal leaves the file:\n{written}");
    assert!(written.contains("cam1:") && written.contains("cam2:"), "the others stand:\n{written}");
    camera.stop().await;
}

/// A TCP tap in front of the camera that counts the connections made through
/// it: one for each start of a source.
async fn tap(camera: u16) -> (u16, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    tokio::spawn(async move {
        while let Ok((mut from, _)) = listener.accept().await {
            seen.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                if let Ok(mut to) = tokio::net::TcpStream::connect(("127.0.0.1", camera)).await {
                    let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
                }
            });
        }
    });
    (port, count)
}

#[tokio::test]
async fn a_rollback_restarts_a_bad_source_once_and_a_kept_source_not_at_all() {
    let Some(tools) = Tools::find() else { return skip("ffmpeg, ffprobe or go2rtc is missing") };
    let camera = FakeCamera::start(&tools).await;
    let (tapped, connects) = tap(camera.rtsp_port).await;
    let good = format!(
        "{}#timeout=10",
        camera.url("h264").replace(&format!(":{}/", camera.rtsp_port), &format!(":{tapped}/"))
    );
    // A port nothing listens on: the bad source an operator typed.
    let bad = format!("rtsp://127.0.0.1:{}/nothing#timeout=10", free_tcp_port());
    let dir = temp_dir("config-v1-rollback");
    let ports = Ports::free();
    let file = dir.join("oxrtc.yaml");
    std::fs::write(&file, text(&ports, &tools.ffmpeg, &format!("  cam: \"{good}\"\n"))).unwrap();
    let run = Run { dir, ports, child: Some(spawn(&file)) };
    wait_healthy(run.ports.api()).await;
    let api = run.ports.api();
    let reader = Reader::start(&tools, &format!("rtsp://127.0.0.1:{}/cam", run.ports.rtsp));
    reader.advances_within("before any change", Duration::from_secs(60)).await;
    assert_eq!(connects.load(Ordering::SeqCst), 1, "one start of the source");

    let newest = || async {
        send(api, "GET", "/api/v1/config/history", None, &[]).await.json()["items"][0]["n"].as_u64().unwrap()
    };
    let patch = |sources: Value| async move {
        let reply = send(api, "PATCH", &format!("{BASE}/cam"), Some(&json!({ "sources": sources })), &[]).await;
        assert_eq!(reply.status, 200, "{}", reply.text());
    };
    let roll_back = |n: u64| async move {
        let reply = send(api, "POST", &format!("/api/v1/config/rollback?to={n}"), None, &[]).await;
        assert_eq!(reply.status, 200, "{}", reply.text());
    };

    // A source that is in both states keeps running through a change and its
    // rollback: the camera is not connected to again.
    patch(json!([good, bad])).await;
    reader.advances_within("with a second source added", Duration::from_secs(30)).await;
    roll_back(newest().await).await;
    reader.advances_within("after that rollback", Duration::from_secs(30)).await;
    assert_eq!(connects.load(Ordering::SeqCst), 1, "a kept source never restarts");

    // A bad patch takes the picture away; the rollback starts the camera once,
    // and the reader that was there all along goes on.
    patch(json!([bad])).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(connects.load(Ordering::SeqCst), 1, "the bad source is not the camera");
    roll_back(newest().await).await;
    reader.advances_within("after the bad source was rolled back", Duration::from_secs(60)).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(connects.load(Ordering::SeqCst), 2, "the source was restarted once, not twice");
    reader.advances_within("still", Duration::from_secs(30)).await;
    camera.stop().await;
}
