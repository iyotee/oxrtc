//! `POST /api/reload` and SIGHUP against the built binary (F22RL1), on a real
//! file: the report says what was applied and what waits; a bad file changes
//! nothing; and, with a real camera (go2rtc serving FFmpeg's test pattern) and
//! two real FFmpeg RTSP readers, the readers of a stream the edit does not
//! touch never stop. Skipped (and passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::reader::Reader;
use common::*;

/// The file as a test writes it: the ports, then what the edit changes.
struct Edit<'a> {
    /// Lines of the `api:` section after `allow_reload` (two-space indented, newline-ended).
    limits: &'a str,
    level: &'a str,
    /// `api.v3`: a key that stays pending restart (its routes are mounted once).
    v3: &'a str,
    streams: &'a str,
}

fn text(ports: &Ports, ffmpeg: Option<&Path>, edit: &Edit) -> String {
    let bin = ffmpeg.map(|p| format!("ffmpeg:\n  bin: \"{}\"\n", p.display())).unwrap_or_default();
    format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n  allow_reload: true\n  v3: {v3}\n{limits}\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         app:\n  watch: false\n  reload_min_interval_ms: 0\n\
         log:\n  level: {level}\n\
         {bin}streams:\n{streams}",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
        v3 = edit.v3,
        level = edit.level,
        limits = edit.limits,
        streams = edit.streams,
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

async fn reload(api: std::net::SocketAddr, user: &str, query: &str) -> serde_json::Value {
    let reply = Request::new("POST", &format!("/api/reload{query}")).auth(user, API_PASS).send(api).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    reply.json()
}

fn strings(report: &serde_json::Value, field: &str) -> Vec<String> {
    report[field].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect()
}

async fn stream_names(api: std::net::SocketAddr, user: &str) -> Vec<String> {
    let reply = Request::new("GET", "/api/streams").auth(user, API_PASS).send(api).await;
    let mut names: Vec<String> = reply.json().as_object().unwrap().keys().cloned().collect();
    names.sort();
    names
}

struct Run {
    dir: PathBuf,
    file: PathBuf,
    ports: Ports,
    child: Option<std::process::Child>,
}

impl Run {
    async fn start(tag: &str, ffmpeg: Option<&Path>, edit: &Edit<'_>) -> Self {
        let dir = temp_dir(tag);
        let ports = Ports::free();
        let file = dir.join("oxrtc.yaml");
        std::fs::write(&file, text(&ports, ffmpeg, edit)).unwrap();
        let child = Some(spawn(&file));
        wait_healthy(ports.api()).await;
        Self { dir, file, ports, child }
    }

    fn write(&self, ffmpeg: Option<&Path>, edit: &Edit) {
        std::fs::write(&self.file, text(&self.ports, ffmpeg, edit)).unwrap();
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn a_reload_applies_what_moved_and_names_what_waits() {
    let first =
        Edit { limits: "", level: "info", v3: "true", streams: "  keep: \"publisher:\"\n  goes: \"publisher:\"\n" };
    let run = Run::start("reload-binary", None, &first).await;
    let api = run.ports.api();
    // Nothing moved: an empty report, and the report is kept.
    let report = reload(api, API_USER, "").await;
    assert_eq!((report["ok"].as_bool(), report["trigger"].as_str()), (Some(true), Some("api")), "{report}");
    assert!(strings(&report, "applied").is_empty() && strings(&report, "pending_restart").is_empty(), "{report}");
    assert_eq!(report["sources"][0]["changed"], false, "{report}");

    // The log level and the streams are applied, `api.v3` waits.
    let second =
        Edit { limits: "", level: "debug", v3: "false", streams: "  keep: \"publisher:\"\n  added: \"publisher:\"\n" };
    run.write(None, &second);
    let report = reload(api, API_USER, "?check").await;
    assert_eq!(report["check"], true);
    assert_eq!(strings(&report, "applied"), ["log.level", "streams.added", "streams.goes"], "{report}");
    assert_eq!(stream_names(api, API_USER).await, ["goes", "keep"], "a check changes nothing");
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["log.level", "streams.added", "streams.goes"], "{report}");
    assert_eq!(strings(&report, "pending_restart"), ["api.v3"], "{report}");
    assert!(report["failed"].as_array().unwrap().is_empty(), "{report}");
    assert_eq!(stream_names(api, API_USER).await, ["added", "keep"]);
    // The running API still serves what it started with.
    let again = reload(api, API_USER, "").await;
    assert!(strings(&again, "applied").is_empty());
    assert_eq!(strings(&again, "pending_restart"), ["api.v3"], "still waiting, still named");

    // A file that is not a configuration changes nothing, and is said.
    std::fs::write(&run.file, "api: [unclosed\n").unwrap();
    let report = reload(api, API_USER, "").await;
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["failed"][0]["component"], "load", "{report}");
    assert_eq!(stream_names(api, API_USER).await, ["added", "keep"], "the server went on as it was");
    // The next good file is applied against the last good one.
    run.write(None, &Edit { limits: "", level: "debug", v3: "false", streams: "  keep: \"publisher:\"\n" });
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["streams.added"], "{report}");
    assert_eq!(stream_names(api, API_USER).await, ["keep"]);

    // `GET /api/reload` keeps what ran, one line each in the log.
    let last = Request::new("GET", "/api/reload").auth(API_USER, API_PASS).send(api).await.json();
    assert_eq!(last["applied"][0], "streams.added");
    let history = Request::new("GET", "/api/reload?history").auth(API_USER, API_PASS).send(api).await.json();
    assert_eq!(history.as_array().unwrap().len(), 5, "{history}");
    let log = Request::new("GET", "/api/log").auth(API_USER, API_PASS).send(api).await.text();
    assert_eq!(log.matches("reload (api").count(), 6, "one line per reload, the check's included:\n{log}");
}

#[tokio::test]
async fn a_changed_credential_is_the_next_requests_and_an_api_change_that_would_open_the_door_is_refused() {
    let first = Edit { limits: "", level: "info", v3: "true", streams: "  keep: \"publisher:\"\n" };
    let run = Run::start("reload-credential", None, &first).await;
    let api = run.ports.api();
    let now = |user: &'static str| Request::new("GET", "/api/streams").auth(user, API_PASS);
    assert_eq!(now(API_USER).send(api).await.status, 200);

    // The user name changes: the reload that asks for it is answered, and the
    // next request of the old name is refused where the new one is served.
    let renamed =
        text(&run.ports, None, &first).replace(&format!("username: \"{API_USER}\""), "username: \"someone-else\"");
    std::fs::write(&run.file, renamed).unwrap();
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["api.username"], "{report}");
    assert!(strings(&report, "pending_restart").is_empty(), "{report}");
    assert_eq!(now(API_USER).send(api).await.status, 401, "the old credential ends with the reload");
    assert_eq!(now("someone-else").send(api).await.status, 200);
    assert!(!report.to_string().contains("someone-else"), "a report never carries a value: {report}");

    // A file that leaves the API with no credential and no explicit opt-in
    // changes nothing: the running one still answers.
    let open = text(&run.ports, None, &first)
        .replace(&format!("  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n"), "");
    std::fs::write(&run.file, open).unwrap();
    let report = reload(api, "someone-else", "").await;
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(now("someone-else").send(api).await.status, 200, "the old settings stay");
    assert_eq!(now("nobody").send(api).await.status, 401);
}

#[cfg(unix)]
#[tokio::test]
async fn sighup_reloads_as_the_route_does() {
    let first = Edit { limits: "", level: "info", v3: "true", streams: "  keep: \"publisher:\"\n" };
    let run = Run::start("reload-sighup", None, &first).await;
    let api = run.ports.api();
    run.write(
        None,
        &Edit {
            limits: "",
            level: "info",
            v3: "true",
            streams: "  keep: \"publisher:\"\n  by_signal: \"publisher:\"\n",
        },
    );
    let pid = run.child.as_ref().unwrap().id();
    assert!(std::process::Command::new("kill").args(["-HUP", &pid.to_string()]).status().unwrap().success());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !stream_names(api, API_USER).await.contains(&"by_signal".to_owned()) {
        assert!(Instant::now() < deadline, "SIGHUP applied nothing");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let last = Request::new("GET", "/api/reload").auth(API_USER, API_PASS).send(api).await.json();
    assert_eq!(last["trigger"], "signal", "{last}");
}

#[tokio::test]
async fn real_readers_of_streams_an_edit_does_not_touch_never_stop() {
    let Some(tools) = Tools::find() else { return skip("ffmpeg, ffprobe or go2rtc is missing") };
    let camera = FakeCamera::start(&tools).await;
    let (h264, h265) = (camera.url("h264"), camera.url("h265"));
    let streams = |extra: &str, third: &str| {
        format!("  cam1: \"{h264}#timeout=10\"\n  cam2: \"{h264}#timeout=10\"\n  cam3: \"{third}#timeout=10\"\n{extra}")
    };
    let baseline = streams("", &h264);
    let first = Edit { limits: "", level: "info", v3: "true", streams: &baseline };
    let run = Run::start("reload-readers", Some(&tools.ffmpeg), &first).await;
    let api = run.ports.api();
    let rtsp = |name: &str| format!("rtsp://127.0.0.1:{}/{name}", run.ports.rtsp);
    let one = Reader::start(&tools, &rtsp("cam1"));
    let two = Reader::start(&tools, &rtsp("cam2"));
    one.advances_within("cam1 before any reload", Duration::from_secs(60)).await;
    two.advances_within("cam2 before any reload", Duration::from_secs(60)).await;

    // (1) the log level, (2) a stream added, (3) another stream's source
    // changed, (4) a stream removed, (5) a source that no driver takes,
    // (6) `api.v3`, which waits for a restart, (7) the same file again,
    // (8) the source put right: each is one reload, and the readers go on.
    let wait = || async {
        one.advances("cam1").await;
        two.advances("cam2").await;
    };
    let step = |level: &'static str, v3: &'static str, extra: &str, third: &str| {
        let text = streams(extra, third);
        let edit = Edit { limits: "", level, v3, streams: &text };
        run.write(Some(&tools.ffmpeg), &edit);
    };
    step("debug", "true", "", &h264);
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["log.level"], "{report}");
    wait().await;
    step("debug", "true", "  extra: \"publisher:\"\n", &h264);
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["streams.extra"], "{report}");
    wait().await;
    step("debug", "true", "  extra: \"publisher:\"\n", &h265);
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["streams.cam3"], "{report}");
    wait().await;
    let no_extra = streams("", &h265);
    run.write(Some(&tools.ffmpeg), &Edit { limits: "", level: "debug", v3: "true", streams: &no_extra });
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["streams.extra"], "{report}");
    assert!(!stream_names(api, API_USER).await.contains(&"extra".to_owned()));
    wait().await;
    step("debug", "true", "  extra: \"nope://x\"\n", &h265);
    let report = reload(api, API_USER, "").await;
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["failed"][0]["component"], "streams", "{report}");
    assert_eq!(report["failed"][0]["keys"][0], "streams.extra", "{report}");
    wait().await;
    step("debug", "false", "  extra: \"nope://x\"\n", &h265);
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "pending_restart"), ["api.v3"], "{report}");
    wait().await;
    let report = reload(api, API_USER, "").await;
    assert_eq!(report["failed"][0]["keys"][0], "streams.extra", "retried at every reload: {report}");
    assert!(strings(&report, "applied").is_empty() || strings(&report, "applied") == ["streams"], "{report}");
    wait().await;
    step("debug", "false", "  extra: \"publisher:\"\n", &h265);
    let report = reload(api, API_USER, "").await;
    assert!(report["failed"].as_array().unwrap().is_empty(), "{report}");
    assert_eq!(strings(&report, "applied"), ["streams.extra"], "{report}");
    wait().await;

    // Never a freeze: a stall of the length of a keyframe interval would
    // show; the camera's own pace sets the floor.
    for (name, reader) in [("cam1", &one), ("cam2", &two)] {
        assert!(reader.stall() < Duration::from_secs(3), "{name} froze for {:?}", reader.stall());
    }
    drop((one, two));
    camera.stop().await;
}

/// F21G2: the limits that apply live are read by what comes next and cut nothing
/// that runs. Two real FFmpeg readers hold a camera; the consumer limit is
/// lowered under them (they go on), a third reader is refused, and the limit
/// raised again admits it.
#[tokio::test]
async fn real_readers_are_never_cut_by_a_lowered_limit_and_a_raised_one_admits_the_next() {
    let Some(tools) = Tools::find() else { return skip("ffmpeg, ffprobe or go2rtc is missing") };
    let camera = FakeCamera::start(&tools).await;
    let streams = format!("  cam1: \"{}#timeout=10\"\n", camera.url("h264"));
    let edit = |limits| Edit { limits, level: "info", v3: "true", streams: &streams };
    let run = Run::start("reload-limits", Some(&tools.ffmpeg), &edit("  max_consumers_per_stream: 4\n")).await;
    let api = run.ports.api();
    let rtsp = format!("rtsp://127.0.0.1:{}/cam1", run.ports.rtsp);
    let consumers = || async {
        let reply = Request::new("GET", "/api/streams").auth(API_USER, API_PASS).send(api).await;
        reply.json()["cam1"]["consumers"].as_array().map_or(0, Vec::len)
    };
    let (one, two) = (Reader::start(&tools, &rtsp), Reader::start(&tools, &rtsp));
    one.advances_within("reader one", Duration::from_secs(60)).await;
    two.advances_within("reader two", Duration::from_secs(60)).await;
    assert_eq!(consumers().await, 2);

    run.write(Some(&tools.ffmpeg), &edit("  max_consumers_per_stream: 1\n"));
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["api.max_consumers_per_stream"], "{report}");
    assert!(strings(&report, "pending_restart").is_empty(), "{report}");
    one.advances("reader one after the limit was lowered").await;
    two.advances("reader two after the limit was lowered").await;
    assert_eq!(consumers().await, 2, "a lowered limit cut a reader");
    let refused = Reader::start(&tools, &rtsp);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(refused.frames(), 0, "a third reader was admitted over the lowered limit");
    assert_eq!(consumers().await, 2);
    one.advances("reader one while a newcomer was refused").await;

    run.write(Some(&tools.ffmpeg), &edit("  max_consumers_per_stream: 4\n"));
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["api.max_consumers_per_stream"], "{report}");
    let admitted = Reader::start(&tools, &rtsp);
    admitted.advances_within("a reader after the limit was raised", Duration::from_secs(30)).await;
    one.advances("reader one").await;
    two.advances("reader two").await;
    for (name, reader) in [("one", &one), ("two", &two)] {
        assert!(reader.stall() < Duration::from_secs(3), "reader {name} froze for {:?}", reader.stall());
    }
    drop((one, two, refused, admitted));
    camera.stop().await;
}

#[tokio::test]
async fn a_rotated_api_password_stops_opening_the_onvif_device_too() {
    const GET_INFO: &str = r#"<s:Envelope xmlns:s="http://www.w3.org/2003/05/soap-envelope"><s:Body><tds:GetDeviceInformation xmlns:tds="http://www.onvif.org/ver10/device/wsdl"/></s:Body></s:Envelope>"#;
    let first = Edit { limits: "", level: "info", v3: "true", streams: "  keep: \"publisher:\"\n" };
    let run = Run::start("reload-onvif-credential", None, &first).await;
    let api = run.ports.api();
    // The device falls back to the API's Basic pair when it has none of its own.
    let info = |password: &'static str| {
        Request::new("POST", "/onvif/device_service")
            .auth(API_USER, password)
            .body("application/soap+xml", GET_INFO.as_bytes())
    };
    assert_eq!(info(API_PASS).send(api).await.status, 200, "the device answers the API's pair");
    let rotated =
        text(&run.ports, None, &first).replace(&format!("password: \"{API_PASS}\""), "password: \"rotated-password\"");
    std::fs::write(&run.file, rotated).unwrap();
    let report = Request::new("POST", "/api/reload").auth(API_USER, API_PASS).send(api).await;
    assert_eq!(report.status, 200, "{}", report.text());
    assert_eq!(report.json()["ok"], true, "{}", report.text());
    assert_eq!(info(API_PASS).send(api).await.status, 401, "the replaced password no longer opens /onvif/");
    assert_eq!(info("rotated-password").send(api).await.status, 200, "the new one does");
}
