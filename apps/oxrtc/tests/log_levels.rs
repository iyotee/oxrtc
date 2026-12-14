//! `log.<module>` on the built binary, the real path (F22LG1): go2rtc and
//! FFmpeg as a camera, FFmpeg's own HLS reader on `stream.m3u8`, and the
//! binary's stdout and `GET /api/log` read as a collector would. go2rtc's
//! `log.hls: debug` under `log.level: warn` shows the HLS module's debug
//! lines and no other module's; a restart from a changed file puts the new
//! levels in force in the same process.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::process::Stdio;
use std::time::Duration;

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;
use tokio::process::Command;

fn config(tools: &Tools, camera: &FakeCamera, ports: &Ports, log: &str) -> String {
    format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n  \
         allow_config_write: true\n  allow_restart: true\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{ffmpeg}\"\n\
         log:\n{log}\
         streams:\n  cam: \"{url}\"\n",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
        ffmpeg = tools.ffmpeg.display(),
        url = camera.url("with_sound"),
    )
}

/// FFmpeg reading the stream's HLS playlist for `seconds`, as VLC would.
async fn read_hls(tools: &Tools, api: std::net::SocketAddr, seconds: u32) {
    let url = format!("http://{API_USER}:{API_PASS}@{api}/api/stream.m3u8?src=cam");
    let output = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-v", "error", "-t", &seconds.to_string(), "-i", &url, "-map", "0", "-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn module_of(line: &str) -> &str {
    line.split(' ').nth(2).unwrap_or_default().trim_matches(['[', ']'])
}

fn level_of(line: &str) -> &str {
    line.split(' ').nth(1).unwrap_or_default()
}

async fn log_api(api: std::net::SocketAddr) -> Vec<serde_json::Value> {
    let reply = Request::new("GET", "/api/log").auth(API_USER, API_PASS).send(api).await;
    assert_eq!(reply.status, 200);
    reply.text().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[tokio::test]
async fn a_module_with_its_own_level_shows_its_lines_and_no_other_module_does() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_sound(&tools).await;
    let dir = temp_dir("log-levels");
    let ports = Ports::free();
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, config(&tools, &camera, &ports, "  level: warn\n  hls: debug\n")).unwrap();
    let mut oxrtc = Oxrtc::start(&path);
    let api = ports.api();
    wait_healthy(api).await;

    read_hls(&tools, api, 4).await;

    let lines = oxrtc.log();
    let hls: Vec<&String> = lines.iter().filter(|l| module_of(l) == "hls").collect();
    assert!(hls.iter().any(|l| level_of(l) == "DBG" && l.contains("hls session started")), "{lines:#?}");
    // Nothing but warnings and errors from any other module: `log.level` is warn.
    // (The version line is written before the file's levels are read.)
    for line in lines.iter().filter(|l| module_of(l) != "hls" && !l.contains("oxrtc version=")) {
        assert!(["WRN", "ERR"].contains(&level_of(line)), "a module without its own level shows {line}");
    }
    // The ring behind GET /api/log is fed after the filter, as go2rtc's.
    let kept = log_api(api).await;
    assert!(kept.iter().any(|l| l["module"] == "hls" && l["level"] == "debug"), "{kept:?}");
    assert!(
        kept.iter()
            .filter(|l| l["message"] != "oxrtc")
            .all(|l| { l["module"] == "hls" || l["level"] == "warn" || l["level"] == "error" }),
        "{kept:?}"
    );

    // The same file with the other levels: a restart in the same process
    // brings them into force, and the stdout shows what the new levels say.
    let change = b"log:\n  level: info\n  hls: error\n  api: debug\n";
    let reply =
        Request::new("PATCH", "/api/config").auth(API_USER, API_PASS).body("application/yaml", change).send(api).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let before = oxrtc.log().len();
    let reply = Request::new("POST", "/api/restart").auth(API_USER, API_PASS).send(api).await;
    assert_eq!(reply.status, 200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    wait_healthy(api).await;
    read_hls(&tools, api, 3).await;
    // A request with no credential: a debug line of the API module.
    assert_eq!(Request::new("GET", "/api/streams").send(api).await.status, 401);
    // What the new levels say: from the new server's first line (the old one
    // was shutting down under its own levels until then).
    let all = oxrtc.log();
    let start = all.iter().skip(before).position(|l| l.contains("[api] listen addr=")).expect("the new server listens");
    let after: Vec<String> = all[before + start..].to_vec();
    assert!(after.iter().any(|l| module_of(l) == "api" && level_of(l) == "DBG"), "{after:#?}");
    assert!(after.iter().all(|l| module_of(l) != "hls"), "log.hls: error hides the HLS debug lines: {after:#?}");
    assert!(after.iter().any(|l| level_of(l) == "INF"), "log.level: info shows the others' info lines: {after:#?}");

    let _ = oxrtc.child.kill().await;
    camera.stop().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_name_that_is_not_a_module_is_said_with_the_table() {
    let dir = temp_dir("log-levels-unknown");
    let ports = Ports::free();
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         rtsp:\n  listen: \"127.0.0.1:{}\"\nwebrtc:\n  listen: \"127.0.0.1:{}\"\n  candidates: []\n\
         log:\n  apii: trace\n  rtsp: loud\n",
        ports.api, ports.rtsp, ports.webrtc
    );
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, text).unwrap();
    let mut oxrtc = Oxrtc::start(&path);
    let api = ports.api();
    wait_healthy(api).await;
    let lines = oxrtc.log();
    let said = lines
        .iter()
        .find(|l| l.contains("log.apii is not a module: api, app, "))
        .unwrap_or_else(|| panic!("{lines:#?}"));
    assert_eq!((level_of(said), module_of(said)), ("WRN", "app"), "{said}");
    assert!(lines.iter().any(|l| l.contains("log.rtsp \"loud\" is unknown; log.level applies to it")), "{lines:#?}");
    // Said, not fatal: the server is up.
    assert!(oxrtc.child.try_wait().unwrap().is_none());
    let _ = oxrtc.child.kill().await;
    let _ = std::fs::remove_dir_all(&dir);
}
