//! `${NAME}` in a configuration file (F22LD2, D132), on the built binary and
//! against go2rtc 1.9.15 where go2rtc's answer is the intended one: the
//! streams a file with placeholders makes, the credential a camera receives
//! from a value put into a URL, and what no sink says.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;

/// The settings that make a run safe on this machine: ports of its own, the
/// API's credential.
fn base(ports: &Ports) -> String {
    format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n  allow_config_read: true\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
    )
}

fn run(dir: &Path, files: &[&Path], env: &[(&str, &str)]) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oxrtc"));
    command.current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    for file in files {
        command.arg("-c").arg(file);
    }
    for (name, value) in env {
        command.env(name, value);
    }
    command.spawn().unwrap()
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

async fn get(ports: &Ports, target: &str) -> Reply {
    Request::new("GET", target).auth(API_USER, API_PASS).send(ports.api()).await
}

/// A camera that wants a password: it answers `401` with a Basic challenge to
/// every request without one, and keeps what each retry sent.
struct Gatekeeper {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Gatekeeper {
    fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = Arc::clone(&log);
                std::thread::spawn(move || serve(stream, &log));
            }
        });
        Self { port, seen }
    }

    async fn credential(&self) -> Option<String> {
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            if let Some(found) = self.seen.lock().unwrap().first().cloned() {
                return Some(found);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        None
    }
}

fn serve(stream: std::net::TcpStream, seen: &Mutex<Vec<String>>) {
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    loop {
        let (mut cseq, mut authorization) = (String::from("1"), None);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let line = line.trim_end().to_owned();
            if line.is_empty() {
                break;
            }
            let lower = line.to_ascii_lowercase();
            if let Some(v) = lower.strip_prefix("cseq:") {
                cseq = v.trim().to_owned();
            }
            if lower.starts_with("authorization: basic ") {
                authorization = line.get("authorization: basic ".len()..).map(str::to_owned);
            }
        }
        let answer = match authorization {
            Some(encoded) => {
                let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap_or_default();
                seen.lock().unwrap().push(String::from_utf8_lossy(&bytes).into_owned());
                format!("RTSP/1.0 404 Not Found\r\nCSeq: {cseq}\r\n\r\n")
            }
            None => {
                format!("RTSP/1.0 401 Unauthorized\r\nCSeq: {cseq}\r\nWWW-Authenticate: Basic realm=\"gate\"\r\n\r\n")
            }
        };
        if writer.write_all(answer.as_bytes()).is_err() {
            return;
        }
    }
}

fn dir_with(tag: &str, name: &str, text: &str) -> (PathBuf, PathBuf) {
    let dir = temp_dir(tag);
    let file = dir.join(name);
    std::fs::write(&file, text).unwrap();
    (dir, file)
}

/// The value reaches the camera byte for byte, whatever it holds, and no sink
/// of the process says it.
#[tokio::test]
async fn a_value_put_into_a_url_arrives_at_the_camera_whole_and_is_said_nowhere() {
    let camera = Gatekeeper::start();
    let ports = Ports::free();
    // A colon and a quote and a space, which a pasted value would hand to YAML.
    let password = "pa:ss'w rd!9";
    let streams = format!("streams:\n  gate: rtsp://admin:${{GATE_PASS}}@127.0.0.1:{}/x\n", camera.port);
    let (dir, file) = dir_with("expand-camera", "oxrtc.yaml", &format!("{}{streams}", base(&ports)));
    let child = run(&dir, &[&file], &[("GATE_PASS", password)]);
    wait_healthy(ports.api()).await;
    // The stream is dialled when something reads it.
    let _ = get(&ports, "/api/frame.jpeg?src=gate").await;
    let received = camera.credential().await;
    assert_eq!(received.as_deref(), Some("admin:pa:ss'w rd!9"), "the camera got another credential");
    let listing = get(&ports, "/api/streams").await.text();
    let log = get(&ports, "/api/log").await.text();
    let config = get(&ports, "/api/config").await.text();
    for (name, said) in [("streams", &listing), ("log", &log)] {
        assert!(!said.contains(password), "{name} says the value: {said}");
    }
    assert!(config.contains("${GATE_PASS}"), "the file is shown as written: {config}");
    assert!(!config.contains(password), "{config}");
    stop(child);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A name from the `env:` section of the first file is found by the second,
/// and a default stands in for what nothing gives.
#[tokio::test]
async fn the_env_section_of_one_file_serves_the_next_and_a_default_stands_in() {
    let ports = Ports::free();
    let dir = temp_dir("expand-env");
    let first = dir.join("first.yaml");
    let second = dir.join("second.yaml");
    std::fs::write(&first, format!("{}env:\n  WHO: from-the-first\n", base(&ports))).unwrap();
    std::fs::write(
        &second,
        "streams:\n  ${WHO}: rtsp://127.0.0.1:9/a\n  other: rtsp://127.0.0.1:9/${PATH_NOPE_AT_ALL:fallback}\n",
    )
    .unwrap();
    let child = run(&dir, &[&first, &second], &[]);
    wait_healthy(ports.api()).await;
    let found = get(&ports, "/api/streams").await.json();
    assert!(found.get("from-the-first").is_some(), "{found}");
    assert!(found["other"].to_string().contains("/fallback"), "{found}");
    stop(child);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A value that holds what ends a line or opens a key does nothing but be a
/// value, and an unset name is said with its line (go2rtc pastes the text:
/// measured, its stream is `rtsp://u:a` for the value `a #b`).
#[tokio::test]
async fn a_hostile_value_stays_a_value_and_an_unset_name_is_said() {
    let ports = Ports::free();
    let text = format!(
        "{}streams:\n  one: rtsp://127.0.0.1:9/${{HOSTILE}}\n  two: rtsp://127.0.0.1:9/${{UNSET_FOR_SURE}}\n",
        base(&ports)
    );
    let (dir, file) = dir_with("expand-hostile", "oxrtc.yaml", &text);
    let child = run(&dir, &[&file], &[("HOSTILE", "a #b: c, d}")]);
    wait_healthy(ports.api()).await;
    let found = get(&ports, "/api/streams").await.json();
    assert_eq!(found.as_object().map(serde_json::Map::len), Some(2), "{found}");
    assert!(found["one"].to_string().contains("a #b: c, d}") || found["one"].to_string().contains("***"), "{found}");
    let log = get(&ports, "/api/log").await.text();
    let line = text.lines().position(|l| l.contains("UNSET_FOR_SURE")).unwrap() + 1;
    let said = format!("${{UNSET_FOR_SURE}} is not set and has no default, line {line}");
    assert!(log.contains(&said), "{log}");
    stop(child);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--check` expands as the run will, with the environment of the check.
#[test]
fn check_reads_the_file_as_the_run_will() {
    let ports = Ports::free();
    let text = format!("{}  max_sessions: ${{LIMIT:12}}\nstreams:\n  a: rtsp://${{HOST_X}}/x\n", base(&ports));
    let (dir, file) = dir_with("expand-check", "oxrtc.yaml", &text);
    let ok = Command::new(env!("CARGO_BIN_EXE_oxrtc")).arg("--check").arg(&file).env("HOST_X", "h").output().unwrap();
    assert_eq!(ok.status.code(), Some(0), "{ok:?}");
    let bad =
        Command::new(env!("CARGO_BIN_EXE_oxrtc")).arg("--check").arg(&file).env("LIMIT", "many").output().unwrap();
    assert_eq!(bad.status.code(), Some(1), "{bad:?}");
    assert!(!String::from_utf8_lossy(&bad.stderr).contains("many"), "{bad:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
