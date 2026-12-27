//! `--print-config` and `GET /api/config?effective` (F22LD3, D165): the
//! effective configuration with each value's source, never a secret, and a
//! text that reads back as the same configuration - on the built binary.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;

/// Twenty values that look like nothing else, so that a hit is a leak.
fn secrets() -> Vec<String> {
    (0..20).map(|n| format!("zq{n:02}-Kx7vRt{n:02}")).collect()
}

fn binary(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_oxrtc"));
    command.stdin(Stdio::null()).args(args);
    command
}

fn everything(out: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// A file that sets the twenty secrets by every route a secret comes in, plus
/// `-c` arguments for two more, a process variable and a credential file.
struct Secrets {
    dir: std::path::PathBuf,
    ports: Ports,
    file: std::path::PathBuf,
    values: Vec<String>,
}

fn secret_setup() -> Secrets {
    let (dir, ports, s) = (temp_dir("print-secrets"), Ports::free(), secrets());
    let creds = dir.join("creds");
    std::fs::create_dir(&creds).unwrap();
    std::fs::write(creds.join("CRED_ONE"), format!("{}\n", s[12])).unwrap();
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: ops\n  password: {p0}\n  allow_config_read: true\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n  username: cam\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n  ice_servers:\n\
         \x20   - urls: turn:t.example:3478\n      username: {p2}\n      credential: {p3}\n\
         \x20   - urls: turn:u.example:3478\n      username: {p4}\n      credential: {p5}\n\
         \x20   - urls: turn:v.example:3478\n      username: {p18}\n      credential: {p19}\n\
         env:\n  CAMPASS: {p6}\n\
         streams:\n  a: rtsp://u:{p7}@10.255.0.1/x\n  b: rtsp://u:${{CAMPASS}}@10.255.0.2/x\n\
         \x20 c: rtsp://10.255.0.3/x?token=${{QTOK}}\n  d: ffmpeg:rtsp://u:{p9}@10.255.0.4/y#video=copy\n\
         \x20 e:\n    - rtsp://u:{p10}@10.255.0.5/x\n    - \"rtsp://10.255.0.5/z#header=Authorization: Bearer {p11}\"\n\
         \x20 f: rtsp://u:${{CRED_ONE}}@10.255.0.6/x\n  g: rtsp://u:{p14}@10.255.0.7/x\n  h: rtsp://u:{p15}@10.255.0.8/x\n\
         \x20 i: rtsp://u:{p16}@10.255.0.9/x\n  j: rtsp://u:{p17}@10.255.0.10/x\n",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
        p0 = s[0],
        p2 = s[2],
        p3 = s[3],
        p4 = s[4],
        p5 = s[5],
        p6 = s[6],
        p7 = s[7],
        p9 = s[9],
        p10 = s[10],
        p11 = s[11],
        p14 = s[14],
        p15 = s[15],
        p16 = s[16],
        p17 = s[17],
        p18 = s[18],
        p19 = s[19],
    );
    let file = dir.join("oxrtc.yaml");
    std::fs::write(&file, text).unwrap();
    Secrets { dir, ports, file, values: s }
}

impl Secrets {
    /// The arguments every command gets, and the environment.
    fn command(&self, mode: &[&str]) -> Command {
        let mut command = binary(mode);
        command.arg("-c").arg(&self.file);
        command.arg("-c").arg(format!("rtsp.password={}", self.values[13]));
        command.arg("-c").arg(format!("api.token={}", self.values[1]));
        command.env("QTOK", &self.values[8]).env("CREDENTIALS_DIRECTORY", self.dir.join("creds"));
        command
    }
}

/// The server answers `GET /api` for the credential of the setup, within ten seconds.
async fn wait_up(setup: &Secrets) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let answer = Request::new("GET", "/api").auth("ops", &setup.values[0]).try_send(setup.ports.api()).await;
        if answer.is_some_and(|reply| reply.status == 200) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "the server never answered");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

async fn ask(setup: &Secrets, path: &str) -> common::Reply {
    Request::new("GET", path).auth("ops", &setup.values[0]).send(setup.ports.api()).await
}

fn assert_no_leak(what: &str, text: &str, values: &[String]) {
    for value in values {
        assert!(!text.contains(value.as_str()), "{what} shows {value}:\n{text}");
    }
}

#[tokio::test]
async fn twenty_secrets_by_five_routes_are_in_no_output_of_any_command_or_route() {
    let setup = secret_setup();
    let print = setup.command(&["--print-config"]).output().unwrap();
    assert_eq!(print.status.code(), Some(0), "{}", everything(&print));
    let shown = everything(&print);
    assert_no_leak("--print-config", &shown, &setup.values);
    assert!(shown.contains("***") && shown.contains("ops") && shown.contains("cam"), "{shown}");
    assert!(shown.contains("# source 1:") && shown.contains("# source 3: api.token"), "{shown}");

    let validate = setup.command(&["--validate-conf"]).output().unwrap();
    assert_eq!(validate.status.code(), Some(0), "{}", everything(&validate));
    assert_no_leak("--validate-conf", &everything(&validate), &setup.values);

    // The running server: the route, both formats, and its own log.
    let log = setup.dir.join("server.log");
    let mut server: Child =
        setup.command(&[]).stdout(Stdio::null()).stderr(std::fs::File::create(&log).unwrap()).spawn().unwrap();
    wait_up(&setup).await;

    let yaml = ask(&setup, "/api/config?effective").await;
    assert_eq!(yaml.status, 200, "{}", yaml.text());
    assert_no_leak("GET /api/config?effective", &yaml.text(), &setup.values);
    let json = ask(&setup, "/api/config?effective&format=json").await;
    assert_eq!(json.status, 200);
    assert_no_leak("GET /api/config?effective&format=json", &json.text(), &setup.values);
    let tree = json.json();
    assert_eq!(tree["config"]["api"]["username"], "ops");
    assert_eq!(tree["config"]["api"]["password"], "***");
    assert!(tree["provenance"]["api.listen"].as_str().unwrap().starts_with("source 1: "), "{tree}");
    assert_eq!(tree["provenance"]["api.token"], "source 3: api.token");
    assert_eq!(ask(&setup, "/api/config?effective&format=toml").await.status, 400);
    // The file route shows the file as written: that one is the operator's own, by design.
    let _ = server.kill();
    let _ = server.wait();
    assert_no_leak("the server's log", &std::fs::read_to_string(&log).unwrap(), &setup.values);
    let _ = std::fs::remove_dir_all(&setup.dir);
}

#[tokio::test]
async fn the_effective_view_needs_the_right_to_read_the_configuration() {
    let (dir, ports) = (temp_dir("print-denied"), Ports::free());
    let inline = format!(
        "{{api: {{listen: '127.0.0.1:{}', username: {API_USER}, password: {API_PASS}}}, rtsp: {{listen: '127.0.0.1:{}'}}, \
         webrtc: {{listen: '127.0.0.1:{}', candidates: []}}}}",
        ports.api, ports.rtsp, ports.webrtc
    );
    let mut server = binary(&["-c", &inline]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    wait_healthy(ports.api()).await;
    let denied = Request::new("GET", "/api/config?effective").auth(API_USER, API_PASS).send(ports.api()).await;
    assert_eq!(denied.status, 403, "{}", denied.text());
    let _ = server.kill();
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a line holds before its trailing `  # source` comment.
fn without_comments(text: &str) -> String {
    text.lines().map(|line| line.split_once("  # ").map_or(line, |(value, _)| value)).collect::<Vec<_>>().join("\n")
}

fn print_of(args: &[&str]) -> String {
    let out = binary(args).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", everything(&out));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn the_printed_text_read_back_is_the_same_configuration() {
    let dir = temp_dir("print-round");
    let ports = Ports::free();
    let file = dir.join("a.yaml");
    std::fs::write(
        &file,
        format!(
            "api:\n  listen: 127.0.0.1:{}\n  allow_unauthenticated: true\n  max_streams: 33\nrtsp:\n  listen: 127.0.0.1:{}\n\
             webrtc:\n  listen: 127.0.0.1:{}\n  candidates: [\"1.2.3.4:8555\", \"x.example\"]\n  ice_servers:\n    - urls: stun:s.example:3478\n\
             streams:\n  one: [\"rtsp://10.0.0.1/x\", \"ffmpeg:rtsp://10.0.0.2/y#video=copy\"]\n  \"two.3\": rtsp://10.0.0.4/z\n\
             log:\n  level: debug\n  api: trace\nhls:\n  segment_ms: 800\napp:\n  watch: false\n",
            ports.api, ports.rtsp, ports.webrtc
        ),
    )
    .unwrap();
    let f = file.to_str().unwrap();
    let first = print_of(&["--print-config", f, "log.level=warn", "{streams: {three: [\"rtsp://10.0.0.9/q\"]}}"]);
    let again = dir.join("b.yaml");
    std::fs::write(&again, &first).unwrap();
    let second = print_of(&["--print-config", again.to_str().unwrap()]);
    assert_eq!(without_comments(&second), without_comments(&first), "{first}\n----\n{second}");
    // The sources are told apart, and a default says so.
    assert!(first.contains("level: warn  # source 2: log.level"), "{first}");
    assert!(first.contains("three:") && first.contains("source 3: inline"), "{first}");
    assert!(first.contains("max_streams: 33  # source 1: "), "{first}");
    assert!(first.contains("max_sessions: 64  # default"), "{first}");
    // Printed twice from the same sources, it is the same text.
    assert_eq!(print_of(&["--print-config", f]), print_of(&["--print-config", f]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_mask_fed_back_is_an_error_not_a_credential() {
    let dir = temp_dir("print-mask");
    let secret = secret_setup();
    let printed = dir.join("printed.yaml");
    let out = secret.command(&["--print-config"]).output().unwrap();
    std::fs::write(&printed, &out.stdout).unwrap();
    for mode in ["--validate-conf", "--print-config"] {
        let fed = binary(&[mode, printed.to_str().unwrap()]).output().unwrap();
        assert_eq!(fed.status.code(), Some(1), "{mode}: {}", everything(&fed));
        let said = everything(&fed);
        assert!(said.contains("ERR:") && said.contains("mask"), "{said}");
    }
    // And a start does not run on it either.
    let started = binary(&["-c", printed.to_str().unwrap()]).output().unwrap();
    assert_eq!(started.status.code(), Some(1), "{}", everything(&started));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&secret.dir);
}

#[test]
fn print_config_with_no_source_and_no_default_file_is_a_usage_error() {
    let dir = temp_dir("print-none");
    let out = binary(&["--print-config"]).current_dir(&dir).env_remove("OXRTC_CONFIG").output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", everything(&out));
    let _ = std::fs::remove_dir_all(&dir);
    let _: &Path = Path::new(".");
}
