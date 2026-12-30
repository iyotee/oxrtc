//! `log.output`, `log.destinations` and `log.file*` on the built binary, the
//! real path (F22LG3): the file read as a shipper would read it, the start
//! refused on a file that cannot be opened, the rotation at a size driven by
//! real HTTP requests, and the lines of a destination list in both places.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;

fn config(ports: &Ports, log: &str) -> String {
    format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         log:\n{log}",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
    )
}

/// The path as the YAML of a Windows file wants it: forward slashes.
fn yaml_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// Waits until `path` holds a line with `needle`.
async fn wait_for(path: &Path, needle: &str) {
    for _ in 0..200 {
        if read(path).contains(needle) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{} never held {needle:?}: {}", path.display(), read(path));
}

struct Run {
    dir: PathBuf,
    oxrtc: Oxrtc,
    ports: Ports,
}

fn start(name: &str, log: impl FnOnce(&Path) -> String) -> Run {
    let dir = temp_dir(name);
    let ports = Ports::free();
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, config(&ports, &log(&dir))).unwrap();
    let oxrtc = Oxrtc::start(&path);
    Run { dir, oxrtc, ports }
}

impl Run {
    async fn stop(mut self) -> Vec<String> {
        let lines = self.oxrtc.log();
        let _ = self.oxrtc.child.kill().await;
        let _ = std::fs::remove_dir_all(&self.dir);
        lines
    }
}

#[tokio::test]
async fn a_file_output_holds_go2rtcs_lines_and_standard_output_none() {
    let run =
        start("log-sink-file", |dir| format!("  level: debug\n  output: 'file:{}'\n", yaml_path(&dir.join("o.log"))));
    wait_healthy(run.ports.api()).await;
    assert_eq!(Request::new("GET", "/api/streams").send(run.ports.api()).await.status, 401);
    let path = run.dir.join("o.log");
    wait_for(&path, "[api]").await;
    let text = read(&path);
    for line in text.lines() {
        assert!(go2rtc_shaped(line), "{line}");
    }
    assert!(text.contains("version="), "the version line is in the file: {text}");
    // The ring `GET /api/log` answers is fed whatever the destination.
    let api = Request::new("GET", "/api/log").auth(API_USER, API_PASS).send(run.ports.api()).await;
    assert!(api.text().contains("\"module\":\"api\""), "{}", api.text());
    let said = run.stop().await;
    assert!(said.iter().all(|l| !l.contains("[api] listen")), "standard output has none of it: {said:?}");
}

#[tokio::test]
async fn a_list_of_destinations_writes_the_same_lines_to_each() {
    let run = start("log-sink-both", |dir| {
        format!("  destinations: [stdout, file]\n  file: '{}'\n", yaml_path(&dir.join("both").join("o.log")))
    });
    wait_healthy(run.ports.api()).await;
    let path = run.dir.join("both").join("o.log");
    wait_for(&path, "[rtsp] listen").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let file = read(&path);
    let said = run.stop().await;
    // Every line of standard output is in the file, and the other way round.
    assert!(said.len() >= 3, "{said:?}");
    for line in &said {
        assert!(file.contains(line.as_str()), "{line} is not in the file: {file}");
    }
    for line in file.lines() {
        assert!(said.iter().any(|s| s == line), "{line} is not on standard output: {said:?}");
    }
}

#[tokio::test]
async fn a_file_that_cannot_be_opened_refuses_the_start_and_names_the_path() {
    let dir = temp_dir("log-sink-refused");
    let ports = Ports::free();
    let blocked = dir.join("blocked.log");
    // A directory where the file should be: no platform opens it for append.
    std::fs::create_dir(&blocked).unwrap();
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, config(&ports, &format!("  output: 'file:{}'\n", yaml_path(&blocked)))).unwrap();
    let mut oxrtc = Oxrtc::start(&path);
    let status = tokio::time::timeout(Duration::from_secs(20), oxrtc.child.wait()).await.expect("exits").unwrap();
    assert_eq!(status.code(), Some(1), "refused with exit 1");
    let said = oxrtc.drain().await.join("\n");
    assert!(said.contains("cannot open the log file") && said.contains("blocked.log"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_file_rotates_at_its_size_and_keeps_the_number_of_files_asked() {
    let run = start("log-sink-rotate", |dir| {
        format!(
            "  level: debug\n  output: 'file:{}'\n  file_max_mib: 1\n  file_keep: 2\n",
            yaml_path(&dir.join("o.log"))
        )
    });
    let api = run.ports.api();
    wait_healthy(api).await;
    let path = run.dir.join("o.log");
    // Real requests, each of which the server logs at debug with its path (240 bytes of it): some 3.5 MiB.
    let target = format!("/api/{}", "a".repeat(240));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let target = target.clone();
        tasks.push(tokio::spawn(async move {
            for _ in 0..1500 {
                let _ = Request::new("GET", &target).send(api).await;
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let size = |n: u32| std::fs::metadata(oxrtc_logsink::rotation::name(&path, n)).map(|m| m.len()).ok();
    let sizes: Vec<Option<u64>> = (0..=3).map(size).collect();
    let _ = run.stop().await;
    assert!(sizes[1].is_some(), "rotated at least once: {sizes:?}");
    assert!(sizes[3].is_none(), "only 2 rotated files are kept: {sizes:?}");
    for rotated in sizes[1..3].iter().flatten() {
        assert!((1024 * 1024 - 4096..=1024 * 1024).contains(rotated), "a rotated file is about 1 MiB: {sizes:?}");
    }
    assert!(sizes[0].unwrap() <= 1024 * 1024, "{sizes:?}");
}

/// What `logrotate` does on Linux: rename the file, then `SIGUSR1`.
#[cfg(unix)]
#[tokio::test]
async fn sigusr1_reopens_a_renamed_file_and_loses_no_line() {
    let run =
        start("log-sink-usr1", |dir| format!("  level: debug\n  output: 'file:{}'\n", yaml_path(&dir.join("o.log"))));
    wait_healthy(run.ports.api()).await;
    let (path, moved) = (run.dir.join("o.log"), run.dir.join("o.log.old"));
    wait_for(&path, "[api]").await;
    std::fs::rename(&path, &moved).unwrap();
    // The open file is the renamed one until the signal.
    Request::new("GET", "/api/before-the-signal").send(run.ports.api()).await;
    wait_for(&moved, "before-the-signal").await;
    let pid = run.oxrtc.child.id().unwrap().to_string();
    assert!(std::process::Command::new("kill").args(["-USR1", &pid]).status().unwrap().success());
    wait_for(&path, "reopening the log files").await;
    Request::new("GET", "/api/after-the-signal").send(run.ports.api()).await;
    wait_for(&path, "after-the-signal").await;
    let (old, new) = (read(&moved), read(&path));
    let _ = run.stop().await;
    assert!(!old.contains("after-the-signal"), "{old}");
    assert!(!new.contains("before-the-signal"), "{new}");
}
