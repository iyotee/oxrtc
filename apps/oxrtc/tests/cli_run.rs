//! The built binary's command line (D63): `-c` and `-v` as go2rtc's, the
//! default file of the working directory, `-c` given several times, `--check`
//! and `-d`. Needs no camera, FFmpeg or go2rtc.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;

fn text(ports: &Ports, streams: &str) -> String {
    format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         streams:\n{streams}",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
    )
}

fn binary() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oxrtc"));
    command.stdin(Stdio::null());
    command
}

/// The binary run in `dir` with `args`, left running.
fn spawn(dir: &Path, args: &[&str]) -> Child {
    binary().current_dir(dir).args(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

async fn streams(api: std::net::SocketAddr) -> serde_json::Value {
    Request::new("GET", "/api/streams").auth(API_USER, API_PASS).send(api).await.json()
}

/// A connection cut before an answer is "not yet" for a launch's wait, not a
/// failure of the test that waits.
#[tokio::test]
async fn a_cut_connection_is_no_answer() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { drop(listener.accept().await.unwrap()) });
    assert!(Request::new("GET", "/api").try_send(addr).await.is_none());
    server.await.unwrap();
}

#[tokio::test]
async fn with_no_flag_a_go2rtc_yaml_in_the_working_directory_is_run() {
    let dir = temp_dir("cli-default");
    let ports = Ports::free();
    std::fs::write(dir.join("go2rtc.yaml"), text(&ports, "  from_go2rtc: rtsp://127.0.0.1:9/x\n")).unwrap();
    let child = spawn(&dir, &[]);
    wait_healthy(ports.api()).await;
    let info = Request::new("GET", "/api").auth(API_USER, API_PASS).send(ports.api()).await.json();
    assert_eq!(info["config_path"], dir.join("go2rtc.yaml").display().to_string(), "{info}");
    assert!(streams(ports.api()).await.get("from_go2rtc").is_some());
    stop(child);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn oxrtc_yaml_is_looked_for_before_go2rtc_yaml() {
    let dir = temp_dir("cli-first");
    let ports = Ports::free();
    std::fs::write(dir.join("go2rtc.yaml"), text(&ports, "  from_go2rtc: rtsp://127.0.0.1:9/x\n")).unwrap();
    std::fs::write(dir.join("oxrtc.yaml"), text(&ports, "  from_oxrtc: rtsp://127.0.0.1:9/x\n")).unwrap();
    let child = spawn(&dir, &[]);
    wait_healthy(ports.api()).await;
    let found = streams(ports.api()).await;
    assert!(found.get("from_oxrtc").is_some() && found.get("from_go2rtc").is_none(), "{found}");
    stop(child);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A go2rtc file that writes the RTSP client's options in go2rtc's spellings
/// loads unchanged (F13C1, D74): every stream is made, and the only thing a
/// camera that is not there says is that it cannot be reached.
#[tokio::test]
async fn a_go2rtc_file_with_the_rtsp_client_options_loads_unchanged() {
    let dir = temp_dir("cli-rtsp-options");
    let ports = Ports::free();
    let spellings = [
        ("tls_unchecked", "rtspx://admin:hunter2@127.0.0.1:9/x"),
        ("tcp", "rtsp://admin:hunter2@127.0.0.1:9/x#transport=tcp"),
        ("video", "rtsp://127.0.0.1:9/x#media=video"),
        ("both", "rtsp://127.0.0.1:9/x#media=video,audio#backchannel=0#timeout=5"),
        ("doorbell", "rtsps://127.0.0.1:9/x#backchannel=0#verify"),
    ];
    let listed: String = spellings.iter().map(|(name, src)| format!("  {name}:\n    - {src}\n")).collect();
    let path = dir.join("go2rtc.yaml");
    std::fs::write(&path, text(&ports, &listed)).unwrap();
    let out = run(&["--check", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let child = spawn(&dir, &[]);
    wait_healthy(ports.api()).await;
    let found = streams(ports.api()).await;
    for (name, _) in spellings {
        let sources = &found[name]["sources"];
        assert_eq!(sources.as_array().map(Vec::len), Some(1), "{name}: {found}");
        let said = sources[0].to_string();
        assert!(!said.contains("hunter2") && !said.contains("unsupported"), "{name}: {said}");
    }
    stop(child);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `OXRTC_CONFIG` names the files of a run with no `-c`, separated as `PATH`
/// is, wherever the working directory is (D110).
#[tokio::test]
async fn oxrtc_config_names_the_files_of_a_run_with_no_flag() {
    let dir = temp_dir("cli-env");
    let elsewhere = temp_dir("cli-env-cwd");
    let ports = Ports::free();
    let first = dir.join("first.yaml");
    let second = dir.join("second.yaml");
    std::fs::write(&first, text(&ports, "  from_first: rtsp://127.0.0.1:9/x\n")).unwrap();
    std::fs::write(&second, "streams:\n  from_second: rtsp://127.0.0.1:9/y\n").unwrap();
    let both = std::env::join_paths([&first, &second]).unwrap();
    let child = binary()
        .current_dir(&elsewhere)
        .env("OXRTC_CONFIG", &both)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_healthy(ports.api()).await;
    let found = streams(ports.api()).await;
    assert!(found.get("from_first").is_some() && found.get("from_second").is_some(), "{found}");
    let info = Request::new("GET", "/api").auth(API_USER, API_PASS).send(ports.api()).await.json();
    assert_eq!(info["config_path"], first.display().to_string(), "the first file is the one written back: {info}");
    stop(child);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&elsewhere);
}

/// A `-c` that names a file which is not there is skipped with a warning, as
/// go2rtc skips it (a container is started from `-c key=value` and no file);
/// when nothing at all was read the missing path is the error (D110).
#[tokio::test]
async fn a_missing_c_file_is_skipped_unless_it_is_all_there_is() {
    let dir = temp_dir("cli-missing");
    let ports = Ports::free();
    let missing = dir.join("not-there.yaml");
    let present = dir.join("present.yaml");
    std::fs::write(&present, text(&ports, "  here: rtsp://127.0.0.1:9/x\n")).unwrap();
    let child = spawn(&dir, &["-c", missing.to_str().unwrap(), "-c", present.to_str().unwrap()]);
    wait_healthy(ports.api()).await;
    assert!(streams(ports.api()).await.get("here").is_some());
    stop(child);

    let out = run(&["-c", missing.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("not-there.yaml"), "the path is what the operator needs: {said}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn with_no_flag_and_no_default_file_it_says_what_to_do_and_exits_2() {
    let dir = temp_dir("cli-none");
    let out = binary().current_dir(&dir).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("oxrtc.yaml") && said.contains("go2rtc.yaml") && said.contains("-c"), "{said}");
    assert!(said.contains("OXRTC_CONFIG"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn short_c_reads_a_file_and_several_c_are_merged_in_order() {
    let dir = temp_dir("cli-merge");
    let ports = Ports::free();
    let path = dir.join("a.yaml");
    std::fs::write(&path, text(&ports, "  first: rtsp://127.0.0.1:9/x\n")).unwrap();
    let child = spawn(
        &dir,
        &["-c", path.to_str().unwrap(), "-c", "{streams: {second: rtsp://127.0.0.1:9/y}}", "-c", "log.level=debug"],
    );
    wait_healthy(ports.api()).await;
    let found = streams(ports.api()).await;
    assert!(found.get("first").is_some() && found.get("second").is_some(), "{found}");
    // The file written back by the API is the first one.
    let info = Request::new("GET", "/api").auth(API_USER, API_PASS).send(ports.api()).await.json();
    assert_eq!(info["config_path"], path.display().to_string(), "{info}");
    stop(child);
    let _ = std::fs::remove_dir_all(&dir);
}

fn run(args: &[&str]) -> Output {
    binary().args(args).output().unwrap()
}

#[test]
fn short_v_prints_the_version_as_dash_version_does() {
    let long = run(&["-version"]);
    let short = run(&["-v"]);
    assert!(short.status.success());
    assert_eq!(short.stdout, long.stdout);
    assert!(run(&["-h"]).status.success());
}

#[test]
fn check_says_a_good_file_is_valid_with_exit_0_and_a_bad_one_what_is_wrong_with_exit_1() {
    let dir = temp_dir("cli-check");
    let ports = Ports::free();
    let good = dir.join("good.yaml");
    std::fs::write(&good, text(&ports, "  a: rtsp://127.0.0.1:9/x\n")).unwrap();
    let out = run(&["--check", good.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("configuration is valid"));

    let bad = dir.join("bad.yaml");
    std::fs::write(&bad, "api:\n  token: t\n  max_streams: hunter2\n").unwrap();
    let out = run(&["--check", bad.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("api.max_streams") && !said.contains("hunter2"), "{said}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("valid\n"));

    let out = run(&["--check", dir.join("missing.yaml").to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    // MediaMTX's spelling of the same flag.
    assert_eq!(run(&["--validate-conf", good.to_str().unwrap()]).status.code(), Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Ends the process `pid` that `-d` printed: the test started it, so the test ends it.
fn end_daemon(pid: &str) {
    if cfg!(windows) {
        let _ = Command::new("taskkill").args(["/F", "/PID", pid]).output();
    } else {
        let _ = Command::new("kill").arg(pid).status();
    }
}

/// `-d` starts a background server and prints its PID as go2rtc does, on
/// every system this program runs on: Windows too, where go2rtc refuses
/// (D112). The PID printed is the server's own: the API answers, and it is
/// asked of the process that is killed afterwards.
#[tokio::test]
async fn daemon_mode_starts_a_background_server_and_prints_its_pid() {
    let dir = temp_dir("cli-daemon");
    let ports = Ports::free();
    let path = dir.join("a.yaml");
    std::fs::write(&path, text(&ports, "  a: rtsp://127.0.0.1:9/x\n")).unwrap();
    // The line goes to a file, not a pipe: on Windows a child inherits every
    // inheritable handle, so a reader of a pipe would see the end of it only
    // when the daemon ends (D112, "Limits").
    let said_in = dir.join("said.txt");
    let started = std::time::Instant::now();
    let status = binary()
        .args(["-d", "-c", path.to_str().unwrap()])
        .stdout(std::fs::File::create(&said_in).unwrap())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{status:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(5), "the parent exits at once");
    let said = std::fs::read_to_string(&said_in).unwrap();
    let pid = said.trim().strip_prefix("Running in daemon mode with PID: ").unwrap().to_owned();
    assert!(pid.parse::<u32>().is_ok_and(|n| n > 0), "{said}");
    wait_healthy(ports.api()).await;
    assert!(streams(ports.api()).await.get("a").is_some());
    end_daemon(&pid);
    // The server is gone with its process: the port stops answering.
    let gone = std::time::Instant::now();
    while Request::new("GET", "/api").auth(API_USER, API_PASS).try_send(ports.api()).await.is_some() {
        assert!(gone.elapsed() < std::time::Duration::from_secs(10), "the daemon is still answering after its kill");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `-d` with a configuration a start would refuse says so on the terminal that asked and exits 1:
/// the background run has no terminal, so it would die unseen after the parent had answered 0.
#[test]
fn daemon_mode_with_a_bad_configuration_fails_in_the_foreground() {
    let dir = temp_dir("cli-daemon-bad");
    let bad = dir.join("bad.yaml");
    std::fs::write(&bad, "api:\n  token: t\n  max_streams: hunter2\n").unwrap();
    let out = run(&["-d", "-c", bad.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("ERR:") && said.contains("api.max_streams") && !said.contains("hunter2"), "{said}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("Running in daemon mode"), "{out:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
