//! `--validate-conf` and `--strict` (F22LD3, D165) on the built binary: "valid"
//! means "starts" and "not valid" means "does not start", held over forty
//! configurations that are really started; the same mistakes through
//! MediaMTX's own `--validate-conf` where its binary is at hand.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::launch::Ports;
use common::*;

fn binary(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oxrtc"));
    command.stdin(Stdio::null()).env_remove("OXRTC_CONFIG").args(args);
    command
}

fn everything(out: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// The settings every case shares, as the first source: ports of its own, the API's credential.
fn base(ports: &Ports) -> String {
    format!(
        "{{api: {{listen: '127.0.0.1:{}', username: admin, password: s3cret-api}}, rtsp: {{listen: '127.0.0.1:{}'}}, \
         webrtc: {{listen: '127.0.0.1:{}', candidates: []}}}}",
        ports.api, ports.rtsp, ports.webrtc
    )
}

/// What a case is: its body (a file after the base) and whether it is valid.
const CASES: &[(&str, &str, bool)] = &[
    ("empty", "", true),
    ("only a comment", "# nothing here\n", true),
    ("one stream", "streams:\n  cam: rtsp://10.255.255.1/x\n", true),
    (
        "several streams",
        "streams:\n  a: rtsp://10.255.255.1/a\n  b: [\"rtsp://10.255.255.2/b\", \"ffmpeg:rtsp://10.255.255.3/c#video=copy\"]\n",
        true,
    ),
    ("json body", "{\"log\": {\"level\": \"debug\"}}", true),
    ("unknown key is a warning", "bogus: 1\n", true),
    ("unknown nested key is a warning", "api:\n  nonsense_key: 1\n", true),
    ("sections oxrtc lacks", "sections_oxrtc_lacks:\n  x: 1\n", true),
    ("an empty value is the default", "webrtc:\n  max_sessions:\n", true),
    ("a default for an unset variable", "log:\n  level: ${OXRTC_LD3_UNSET_A:warn}\n", true),
    ("hls tuning", "hls:\n  segment_ms: 800\n", true),
    ("a module's level", "log:\n  level: info\n  api: debug\n", true),
    ("no watcher", "app:\n  watch: false\n", true),
    ("an ice server by url", "webrtc:\n  ice_servers:\n    - urls: stun:s.example:3478\n", true),
    ("an rtsp credential pair", "rtsp:\n  username: u\n  password: p\n", true),
    ("a stream whose host is nowhere", "streams:\n  far: rtsp://10.255.255.1:9/x\n", true),
    ("a stream a start would skip is a warning", "streams:\n  bad: not a url\n", true),
    ("a limit", "api:\n  max_streams: 8\n", true),
    ("strict off said out loud", "app:\n  strict: false\nbogus: 1\n", true),
    ("a stream named with a dot", "streams:\n  \"a.b\": rtsp://10.255.255.1/x\n", true),
    ("a wrong type", "api:\n  max_streams: lots\n", false),
    ("a wrong boolean", "app:\n  watch: sometimes\n", false),
    ("a negative number", "webrtc:\n  max_sessions: -5\n", false),
    ("zero where one is the least", "webrtc:\n  max_sessions: 0\n", false),
    ("garbage", "a: [\n", false),
    ("a list at the top", "- a\n- b\n", false),
    ("a number for the streams", "streams: 5\n", false),
    ("a list for the api", "api: [1, 2]\n", false),
    ("an empty listen", "rtsp:\n  listen: ''\n", false),
    ("a listen that is no address", "api:\n  listen: nope\n", false),
    ("no credential", "api:\n  username: ~\n  password: ~\n", false),
    ("half a credential", "rtsp:\n  password: p\n", false),
    ("tls with no certificate", "api:\n  tls_listen: '127.0.0.1:0'\n", false),
    (
        "a certificate that is not there",
        "api:\n  tls_listen: '127.0.0.1:0'\n  tls_cert: /nowhere/c.pem\n  tls_key: /nowhere/k.pem\n",
        false,
    ),
    ("a poll interval out of range", "app:\n  watch_poll_ms: 5\n", false),
    ("strict with an unknown key", "app:\n  strict: true\nbogus: 1\n", false),
    ("strict with an unset variable", "app:\n  strict: true\nlog:\n  level: ${OXRTC_LD3_UNSET_B}\n", false),
    ("strict with a stream a start would skip", "app:\n  strict: true\nstreams:\n  bad: not a url\n", false),
    ("a mask where a password belongs", "api:\n  password: '***'\n", false),
    ("ice servers of the wrong shape", "webrtc:\n  ice_servers: 5\n", false),
];

async fn start_and_stop(args: &[&str], ports: &Ports) -> Result<(), String> {
    let mut child: Child = binary(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let answered = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Err(format!("exited with {status}"));
        }
        let reply = Request::new("GET", "/api").auth("admin", "s3cret-api").try_send(ports.api()).await;
        if reply.is_some_and(|r| r.status == 200) {
            break Ok(());
        }
        if Instant::now() > deadline {
            break Err("never answered".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let _ = child.kill();
    let _ = child.wait();
    answered
}

#[tokio::test]
async fn valid_means_it_starts_and_not_valid_means_it_does_not() {
    assert_eq!(CASES.len(), 40);
    let dir = temp_dir("validate-contract");
    for (index, (name, body, valid)) in CASES.iter().enumerate() {
        let ports = Ports::free();
        let (inline, file) = (base(&ports), dir.join(format!("case{index}.yaml")));
        std::fs::write(&file, body).unwrap();
        let args = ["-c", inline.as_str(), "-c", file.to_str().unwrap()];
        let mut check = vec!["--validate-conf"];
        check.extend(args);
        let out = binary(&check).output().unwrap();
        let said = everything(&out);
        assert_eq!(out.status.code(), Some(i32::from(!valid)), "{name}: {said}");
        if *valid {
            assert!(said.contains("configuration is valid"), "{name}: {said}");
            start_and_stop(&args, &ports)
                .await
                .unwrap_or_else(|why| panic!("{name} validates and does not start: {why}"));
        } else {
            assert!(String::from_utf8_lossy(&out.stderr).starts_with("ERR: "), "{name}: {said}");
            assert!(!said.contains("configuration is valid"), "{name}: {said}");
            // The same sources through a start: it must not come up.
            if let Ok(()) = start_and_stop(&args, &ports).await {
                panic!("{name} does not validate and starts");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--strict` on a run, on the check and on the print, and what it does not touch.
#[test]
fn strict_is_a_flag_of_the_run_the_check_and_the_print() {
    let dir = temp_dir("validate-strict");
    let ports = Ports::free();
    let (inline, file) = (base(&ports), dir.join("a.yaml"));
    std::fs::write(&file, "bogus: 1\n").unwrap();
    let (f, i) = (file.to_str().unwrap(), inline.as_str());
    let loose = binary(&["--validate-conf", "-c", i, "-c", f]).output().unwrap();
    assert_eq!(loose.status.code(), Some(0), "{}", everything(&loose));
    assert!(everything(&loose).contains("unknown key bogus ignored"), "{}", everything(&loose));
    for args in [
        &["--validate-conf", "--strict", "-c", i, "-c", f][..],
        &["--strict", "--validate-conf", "-c", i, "-c", f],
        &["--print-config", "--strict", "-c", i, "-c", f],
        &["--strict", "-c", i, "-c", f],
    ] {
        let out = binary(args).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}: {}", everything(&out));
        let said = everything(&out);
        assert!(said.contains("app.strict") && said.contains("unknown key bogus"), "{args:?}: {said}");
    }
    // It beats a file that says false, and it is in the print as a source of its own.
    std::fs::write(&file, "app:\n  strict: false\n").unwrap();
    let printed = binary(&["--print-config", "--strict", "-c", i, "-c", f]).output().unwrap();
    assert_eq!(printed.status.code(), Some(0), "{}", everything(&printed));
    assert!(String::from_utf8_lossy(&printed.stdout).contains("strict: true  # source 3: app.strict"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sources are listed in order, the first error is told once, and a key=value never shows its value.
#[test]
fn the_report_lists_the_sources_and_never_a_value() {
    let dir = temp_dir("validate-report");
    let ports = Ports::free();
    let (inline, file) = (base(&ports), dir.join("a.yaml"));
    std::fs::write(&file, "log:\n  level: info\n").unwrap();
    let out = binary(&["--validate-conf", &inline, file.to_str().unwrap(), "api.token=hunter2x"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", everything(&out));
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines[0], "configuration source 1: inline", "{said}");
    assert_eq!(lines[1], format!("configuration source 2: {}", file.display()), "{said}");
    assert_eq!(lines[2], "configuration source 3: api.token (key=value)", "{said}");
    assert_eq!(lines.last(), Some(&"configuration is valid"), "{said}");
    assert!(!said.contains("hunter2x"));
    let bad = binary(&["--validate-conf", &inline, "api.max_streams=hunter2x"]).output().unwrap();
    assert_eq!(bad.status.code(), Some(1));
    assert!(
        !everything(&bad).contains("hunter2x") && everything(&bad).contains("api.max_streams"),
        "{}",
        everything(&bad)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// MediaMTX's own `--validate-conf` on the same kind of mistake: (name, its
/// text, oxrtc's text, MediaMTX's exit code, oxrtc's, `--strict` for oxrtc).
const AGAINST: &[(&str, &str, &str, i32, i32, bool)] = &[
    ("a good file", "logLevel: debug\n", "log:\n  level: debug\n", 0, 0, false),
    ("an empty file", "", "", 0, 0, false),
    ("an unknown key", "bogusKey: 1\n", "bogus: 1\n", 1, 1, true),
    ("an unknown key, not strict", "bogusKey: 1\n", "bogus: 1\n", 1, 0, false),
    (
        "a duration that is no duration",
        "readTimeout: hunter2x\n",
        "rtsp:\n  request_timeout_seconds: hunter2x\n",
        1,
        1,
        false,
    ),
    ("a boolean that is no boolean", "api: hunter2x\n", "app:\n  watch: hunter2x\n", 1, 1, false),
    ("a number below its least", "writeQueueSize: -5\n", "webrtc:\n  max_sessions: -5\n", 1, 1, false),
    ("zero where one is the least", "writeQueueSize: 0\n", "webrtc:\n  max_sessions: 0\n", 1, 1, false),
    ("a list where a text is", "logLevel: [hunter2x]\n", "log:\n  level: [hunter2x]\n", 1, 1, false),
    ("a number where a map is", "paths: 5\n", "streams: 5\n", 1, 1, false),
    ("garbage YAML", "a: [\n", "a: [\n", 1, 1, false),
    ("the same key twice", "logLevel: info\nlogLevel: debug\n", "log:\n  level: info\n  level: debug\n", 1, 1, false),
    ("a word out of a list of words", "rtspTransports: [hunter2x]\n", "rtsp:\n  transports: [hunter2x]\n", 1, 1, false),
    ("an empty address", "rtspAddress: ''\n", "rtsp:\n  listen: ''\n", 1, 1, false),
    ("an address that is no address", "rtspAddress: nowhere\n", "rtsp:\n  listen: nowhere\n", 0, 1, false),
    ("a log level that is none", "logLevel: hunter2x\n", "log:\n  level: hunter2x\n", 1, 0, false),
];

fn mediamtx() -> Option<PathBuf> {
    let path = std::env::var_os("OXRTC_MEDIAMTX").map(PathBuf::from).filter(|p| p.is_file());
    if path.is_none() {
        skip("OXRTC_MEDIAMTX does not name MediaMTX's binary");
    }
    path
}

#[test]
fn the_same_mistakes_through_mediamtx_and_oxrtc() {
    let Some(reference) = mediamtx() else { return };
    let dir = temp_dir("validate-mediamtx");
    for (name, theirs, ours, their_exit, our_exit, strict) in AGAINST {
        let (their_file, our_file) = (dir.join("mediamtx.yml"), dir.join("oxrtc.yaml"));
        std::fs::write(&their_file, theirs).unwrap();
        // The API's credential is the one thing oxrtc's valid file needs that MediaMTX's does not.
        let base = "{api: {allow_unauthenticated: true}}";
        std::fs::write(&our_file, ours).unwrap();
        let mtx = Command::new(&reference).arg("--validate-conf").arg(&their_file).output().unwrap();
        assert_eq!(mtx.status.code(), Some(*their_exit), "{name}: MediaMTX said {}", everything(&mtx));
        let mut args = vec!["--validate-conf", base];
        args.push(our_file.to_str().unwrap());
        if *strict {
            args.push("--strict");
        }
        let oxrtc = binary(&args).output().unwrap();
        let said = everything(&oxrtc);
        assert_eq!(oxrtc.status.code(), Some(*our_exit), "{name}: {said}");
        if *our_exit == 1 {
            assert!(String::from_utf8_lossy(&oxrtc.stderr).starts_with("ERR: "), "{name}: {said}");
        }
        // MediaMTX quotes the offending value ("invalid duration"); oxrtc names the key and never the value.
        assert!(!said.contains("hunter2x"), "{name}: {said}");
    }
    let _: &Path = dir.as_path();
    let _ = std::fs::remove_dir_all(&dir);
}
