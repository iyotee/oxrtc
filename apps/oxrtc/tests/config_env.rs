//! `OXRTC_<SECTION>_<KEY>` through the built binary (F22KY3): a configuration
//! made only of the environment starts, the environment beats a file and says
//! so in the effective view, and a bad value names its variable and never its
//! text. Needs no camera, FFmpeg or go2rtc.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;

/// The binary in `dir`, with no `OXRTC_*` variable of the test run's own and
/// the ones of a start made of the environment alone.
fn command(dir: &Path, ports: &Ports) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oxrtc"));
    command.current_dir(dir).stdin(Stdio::null());
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().to_ascii_uppercase().starts_with("OXRTC_") {
            command.env_remove(name);
        }
    }
    command
        .env("OXRTC_API_LISTEN", format!("127.0.0.1:{}", ports.api))
        .env("OXRTC_API_USERNAME", API_USER)
        .env("OXRTC_API_PASSWORD", API_PASS)
        .env("OXRTC_API_ALLOW_CONFIG_READ", "yes")
        .env("OXRTC_RTSP_LISTEN", format!("127.0.0.1:{}", ports.rtsp))
        .env("OXRTC_WEBRTC_LISTEN", format!("127.0.0.1:{}", ports.webrtc))
        .env("OXRTC_WEBRTC_CANDIDATES", "");
    command
}

fn everything(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

async fn get(ports: &Ports, path: &str) -> Reply {
    Request::new("GET", path).auth(API_USER, API_PASS).send(ports.api()).await
}

#[tokio::test]
async fn a_configuration_made_only_of_the_environment_starts_and_says_where_each_value_came_from() {
    let dir = temp_dir("env-only");
    let ports = Ports::free();
    let child = command(&dir, &ports)
        .env("OXRTC_STREAMS_CAM", "rtsp://127.0.0.1:9/x")
        .env("OXRTC_STREAMS_PORCH_0", "rtsp://127.0.0.1:9/a")
        .env("OXRTC_STREAMS_PORCH_1", "rtsp://127.0.0.1:9/b")
        .env("OXRTC_LOG_LEVEL", "WARN")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_healthy(ports.api()).await;
    let info = get(&ports, "/api").await.json();
    assert!(info.get("config_path").is_none_or(|path| path.is_null() || path == ""), "{info}");
    let streams = get(&ports, "/api/streams").await.json();
    assert!(streams.get("cam").is_some() && streams.get("porch").is_some(), "{streams}");
    let effective = get(&ports, "/api/config?effective&format=json").await;
    assert_eq!(effective.status, 200, "{}", effective.text());
    let tree = effective.json();
    assert_eq!(tree["config"]["log"]["level"], "warn", "{tree}");
    assert_eq!(tree["provenance"]["log.level"].as_str().unwrap().split(": ").last(), Some("env OXRTC_LOG_LEVEL"));
    assert_eq!(tree["config"]["api"]["password"], "***");
    assert!(!effective.text().contains(API_PASS), "the password is shown");
    stop(child);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_environment_beats_the_file() {
    let dir = temp_dir("env-over-file");
    let ports = Ports::free();
    let file = dir.join("oxrtc.yaml");
    std::fs::write(&file, "log:\n  level: debug\nstreams:\n  from_file: rtsp://127.0.0.1:9/x\n").unwrap();
    let child = command(&dir, &ports)
        .env("OXRTC_LOG_LEVEL", "error")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_healthy(ports.api()).await;
    let tree = get(&ports, "/api/config?effective&format=json").await.json();
    assert_eq!(tree["config"]["log"]["level"], "error", "{tree}");
    assert!(tree["provenance"]["log.level"].as_str().unwrap().ends_with("env OXRTC_LOG_LEVEL"), "{tree}");
    assert!(get(&ports, "/api/streams").await.json().get("from_file").is_some(), "the file's other keys stay");
    stop(child);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_bad_value_stops_the_start_naming_the_variable_and_never_its_text() {
    let dir = temp_dir("env-bad");
    let ports = Ports::free();
    let output = command(&dir, &ports).env("OXRTC_WEBRTC_MAX_SESSIONS", "lots-of-secret-text").output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", everything(&output));
    let said = everything(&output);
    assert!(said.contains("OXRTC_WEBRTC_MAX_SESSIONS: expected a whole number of at least 1"), "{said}");
    assert!(!said.contains("lots-of-secret-text"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_variable_that_matches_no_key_is_a_warning_and_an_error_under_strict() {
    let dir = temp_dir("env-unknown");
    let ports = Ports::free();
    let plain = command(&dir, &ports).env("OXRTC_API_LISTAN", ":1984").arg("--validate-conf").output().unwrap();
    let said = everything(&plain);
    assert_eq!(plain.status.code(), Some(0), "{said}");
    assert!(said.contains("OXRTC_API_LISTAN") && said.contains("configuration is valid"), "{said}");
    let strict =
        command(&dir, &ports).env("OXRTC_API_LISTAN", ":1984").args(["--validate-conf", "--strict"]).output().unwrap();
    assert_eq!(strict.status.code(), Some(1), "{}", everything(&strict));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn print_config_shows_the_variable_as_the_source() {
    let dir = temp_dir("env-print");
    let ports = Ports::free();
    let output = command(&dir, &ports).env("OXRTC_HLS_SEGMENT_MS", "2000").arg("--print-config").output().unwrap();
    let said = everything(&output);
    assert_eq!(output.status.code(), Some(0), "{said}");
    assert!(said.contains("env OXRTC_HLS_SEGMENT_MS"), "{said}");
    assert!(!said.contains(API_PASS), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}
