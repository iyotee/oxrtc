//! `POST /api/reload` and SIGHUP against the built binary (F22RL1), on a real
//! file: the report says what was applied and what waits; a bad file changes
//! nothing; and, with a real camera (go2rtc serving FFmpeg's test pattern) and
//! two real FFmpeg RTSP readers, the readers of a stream the edit does not
//! touch never stop. Skipped (and passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

/// The file as a test writes it: the ports, then what the edit changes.
struct Edit<'a> {
    level: &'a str,
    user: &'a str,
    streams: &'a str,
}

fn text(ports: &Ports, ffmpeg: Option<&Path>, edit: &Edit) -> String {
    let bin = ffmpeg.map(|p| format!("ffmpeg:\n  bin: \"{}\"\n", p.display())).unwrap_or_default();
    format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{user}\"\n  password: \"{API_PASS}\"\n  allow_reload: true\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         app:\n  reload_min_interval_ms: 0\n\
         log:\n  level: {level}\n\
         {bin}streams:\n{streams}",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
        user = edit.user,
        level = edit.level,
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
    let first = Edit { level: "info", user: API_USER, streams: "  keep: \"publisher:\"\n  goes: \"publisher:\"\n" };
    let run = Run::start("reload-binary", None, &first).await;
    let api = run.ports.api();
    // Nothing moved: an empty report, and the report is kept.
    let report = reload(api, API_USER, "").await;
    assert_eq!((report["ok"].as_bool(), report["trigger"].as_str()), (Some(true), Some("api")), "{report}");
    assert!(strings(&report, "applied").is_empty() && strings(&report, "pending_restart").is_empty(), "{report}");
    assert_eq!(report["sources"][0]["changed"], false, "{report}");

    // The log level and the streams are applied, the user name waits.
    let second =
        Edit { level: "debug", user: "someone-else", streams: "  keep: \"publisher:\"\n  added: \"publisher:\"\n" };
    run.write(None, &second);
    let report = reload(api, API_USER, "?check").await;
    assert_eq!(report["check"], true);
    assert_eq!(strings(&report, "applied"), ["log.level", "streams.added", "streams.goes"], "{report}");
    assert_eq!(stream_names(api, API_USER).await, ["goes", "keep"], "a check changes nothing");
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["log.level", "streams.added", "streams.goes"], "{report}");
    assert_eq!(strings(&report, "pending_restart"), ["api.username"], "{report}");
    assert!(report["failed"].as_array().unwrap().is_empty(), "{report}");
    assert!(!report.to_string().contains("someone-else"), "a report never carries a value: {report}");
    assert_eq!(stream_names(api, API_USER).await, ["added", "keep"]);
    // The running API still answers to the user it started with.
    let again = reload(api, API_USER, "").await;
    assert!(strings(&again, "applied").is_empty());
    assert_eq!(strings(&again, "pending_restart"), ["api.username"], "still waiting, still named");

    // A file that is not a configuration changes nothing, and is said.
    std::fs::write(&run.file, "api: [unclosed\n").unwrap();
    let report = reload(api, API_USER, "").await;
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["failed"][0]["component"], "load", "{report}");
    assert_eq!(stream_names(api, API_USER).await, ["added", "keep"], "the server went on as it was");
    // The next good file is applied against the last good one.
    run.write(None, &Edit { level: "debug", user: "someone-else", streams: "  keep: \"publisher:\"\n" });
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
    assert!(!log.contains("someone-else"), "{log}");
}

#[cfg(unix)]
#[tokio::test]
async fn sighup_reloads_as_the_route_does() {
    let first = Edit { level: "info", user: API_USER, streams: "  keep: \"publisher:\"\n" };
    let run = Run::start("reload-sighup", None, &first).await;
    let api = run.ports.api();
    run.write(
        None,
        &Edit { level: "info", user: API_USER, streams: "  keep: \"publisher:\"\n  by_signal: \"publisher:\"\n" },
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

/// A real FFmpeg RTSP reader counting the frames it receives (`-progress`).
struct Reader {
    /// Held so that the reader dies with the test (`kill_on_drop`).
    _child: Child,
    seen: Arc<Mutex<Seen>>,
}

#[derive(Default)]
struct Seen {
    /// Progress reports in which the frame count or the media time moved.
    frames: u64,
    count: u64,
    media_us: i64,
    /// The first progress lines, for a failure message.
    raw: String,
    last_advance: Option<Instant>,
    longest_stall: Duration,
    /// What FFmpeg said on its error output (a reader that never gets a frame says why).
    said: String,
}

impl Reader {
    fn start(tools: &Tools, url: &str) -> Self {
        let mut child = Command::new(&tools.ffmpeg)
            .args(["-hide_banner", "-loglevel", "warning", "-nostats", "-rtsp_transport", "tcp", "-i", url])
            .args(["-map", "0:v:0", "-c", "copy", "-f", "null", "-"])
            .args(["-progress", "pipe:1", "-stats_period", "0.2"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let said = seen.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut seen = said.lock().unwrap();
                if seen.said.len() < 4096 {
                    seen.said.push_str(&line);
                    seen.said.push('\n');
                }
            }
        });
        let sink = seen.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut seen = sink.lock().unwrap();
                // The frame counter of a stream copy is not the same on every
                // FFmpeg release (the CI's Ubuntu 24.04 has 6.1, and a reader
                // there showed no frame in 60 s): the media time written
                // (`out_time_us`) is what moves on all of them.
                if seen.raw.len() < 600 {
                    seen.raw.push_str(&line);
                    seen.raw.push(' ');
                }
                let moved = if let Some(count) = line.strip_prefix("frame=").and_then(|n| n.trim().parse::<u64>().ok())
                {
                    let moved = count > seen.count;
                    seen.count = seen.count.max(count);
                    moved
                } else if let Some(us) = line.strip_prefix("out_time_us=").and_then(|n| n.trim().parse::<i64>().ok()) {
                    let moved = us > seen.media_us;
                    seen.media_us = seen.media_us.max(us);
                    moved
                } else {
                    false
                };
                if moved {
                    let now = Instant::now();
                    if let Some(before) = seen.last_advance {
                        seen.longest_stall = seen.longest_stall.max(now - before);
                    }
                    seen.frames += 1;
                    seen.last_advance = Some(now);
                }
            }
        });
        Self { _child: child, seen }
    }

    fn frames(&self) -> u64 {
        self.seen.lock().unwrap().frames
    }

    fn stall(&self) -> Duration {
        self.seen.lock().unwrap().longest_stall
    }

    async fn advances(&self, what: &str) {
        self.advances_within(what, Duration::from_secs(8)).await;
    }

    /// The first frames of a cold camera wait for the camera's first
    /// keyframe, and a CI runner takes longer than a developer's machine to
    /// start FFmpeg twice (the camera's and the reader's): a longer deadline
    /// there, the short one once everything flows.
    async fn advances_within(&self, what: &str, within: Duration) {
        let before = self.frames();
        let deadline = Instant::now() + within;
        while self.frames() < before + 10 {
            if Instant::now() >= deadline {
                let seen = self.seen.lock().unwrap();
                panic!(
                    "{what}: the reader stopped at report {before}; FFmpeg said: {}; its first progress: {}",
                    seen.said, seen.raw
                );
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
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
    let first = Edit { level: "info", user: API_USER, streams: &baseline };
    let run = Run::start("reload-readers", Some(&tools.ffmpeg), &first).await;
    let api = run.ports.api();
    let rtsp = |name: &str| format!("rtsp://127.0.0.1:{}/{name}", run.ports.rtsp);
    let one = Reader::start(&tools, &rtsp("cam1"));
    let two = Reader::start(&tools, &rtsp("cam2"));
    one.advances_within("cam1 before any reload", Duration::from_secs(60)).await;
    two.advances_within("cam2 before any reload", Duration::from_secs(60)).await;

    // (1) the log level, (2) a stream added, (3) another stream's source
    // changed, (4) a stream removed, (5) a source that no driver takes,
    // (6) a user name that waits for a restart, (7) the same file again,
    // (8) the source put right: each is one reload, and the readers go on.
    let wait = || async {
        one.advances("cam1").await;
        two.advances("cam2").await;
    };
    let step = |level: &'static str, user: &'static str, extra: &str, third: &str| {
        let text = streams(extra, third);
        let edit = Edit { level, user, streams: &text };
        run.write(Some(&tools.ffmpeg), &edit);
    };
    step("debug", API_USER, "", &h264);
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["log.level"], "{report}");
    wait().await;
    step("debug", API_USER, "  extra: \"publisher:\"\n", &h264);
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["streams.extra"], "{report}");
    wait().await;
    step("debug", API_USER, "  extra: \"publisher:\"\n", &h265);
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["streams.cam3"], "{report}");
    wait().await;
    let no_extra = streams("", &h265);
    run.write(Some(&tools.ffmpeg), &Edit { level: "debug", user: API_USER, streams: &no_extra });
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "applied"), ["streams.extra"], "{report}");
    assert!(!stream_names(api, API_USER).await.contains(&"extra".to_owned()));
    wait().await;
    step("debug", API_USER, "  extra: \"nope://x\"\n", &h265);
    let report = reload(api, API_USER, "").await;
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["failed"][0]["component"], "streams", "{report}");
    assert_eq!(report["failed"][0]["keys"][0], "streams.extra", "{report}");
    wait().await;
    step("debug", "someone-else", "  extra: \"nope://x\"\n", &h265);
    let report = reload(api, API_USER, "").await;
    assert_eq!(strings(&report, "pending_restart"), ["api.username"], "{report}");
    wait().await;
    let report = reload(api, API_USER, "").await;
    assert_eq!(report["failed"][0]["keys"][0], "streams.extra", "retried at every reload: {report}");
    assert!(strings(&report, "applied").is_empty() || strings(&report, "applied") == ["streams"], "{report}");
    wait().await;
    step("debug", "someone-else", "  extra: \"publisher:\"\n", &h265);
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
