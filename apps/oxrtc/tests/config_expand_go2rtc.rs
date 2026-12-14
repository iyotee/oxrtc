//! `${NAME}` in a configuration file read by go2rtc 1.9.15 and by oxrtc with
//! the same environment (F22LD2, D132): the streams `/api/streams` lists are
//! compared where go2rtc's answer is the intended one, and each place oxrtc
//! answers otherwise is asserted with its reason. Skipped when go2rtc is not
//! found (a failure where `OXRTC_NO_SKIP` is set, as in CI).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine;
use common::launch::{API_PASS, API_USER, Ports};
use common::temp_dir;

/// What a server lists: its streams by name and their producers' addresses.
type Listing = BTreeMap<String, Vec<String>>;

/// What running the files came to.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Lists(Listing),
    /// The process exited instead of serving.
    Refuses,
}

/// What oxrtc lists instead (`None`: it refuses to start) and why.
type Divergence = (Option<&'static [(&'static str, &'static str)]>, &'static str);

struct Case {
    name: &'static str,
    /// The files, in order, each a text with its own `${}`.
    files: &'static [&'static str],
    env: &'static [(&'static str, &'static str)],
    /// Files of the credentials directory, and whether a file one level up
    /// (`../outside`) exists.
    credentials: &'static [(&'static str, &'static str)],
    /// What both servers list.
    go2rtc: &'static [(&'static str, &'static str)],
    /// Where oxrtc answers otherwise: what it lists (`None`: it refuses to
    /// start) and why.
    oxrtc: Option<Divergence>,
}

const fn plain(
    name: &'static str,
    file: &'static [&'static str],
    env: &'static [(&'static str, &'static str)],
    go2rtc: &'static [(&'static str, &'static str)],
) -> Case {
    Case { name, files: file, env, credentials: &[], go2rtc, oxrtc: None }
}

const U_LIVE: &str = "rtsp://127.0.0.1:9/live";
/// What both servers list of an address that holds a substituted value.
const U_MASKED: &str = "rtsp://127.0.0.1:9/***";

fn cases() -> Vec<Case> {
    vec![
        plain("set", &["streams:\n  cam: rtsp://127.0.0.1:9/${P}\n"], &[("P", "live")], &[("cam", U_MASKED)]),
        plain("unset with a default", &["streams:\n  cam: rtsp://127.0.0.1:9/${P:live}\n"], &[], &[("cam", U_LIVE)]),
        plain(
            "unset without a default stays as written",
            &["streams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            &[],
            &[("cam", "rtsp://127.0.0.1:9/${P}")],
        ),
        plain(
            "a default holding a colon",
            &["streams:\n  cam: rtsp://127.0.0.1:9/${P:a:b}\n"],
            &[],
            &[("cam", "rtsp://127.0.0.1:9/a:b")],
        ),
        plain(
            "a dash after the colon is part of the default",
            &["streams:\n  cam: rtsp://127.0.0.1:9/${P:-b}\n"],
            &[],
            &[("cam", "rtsp://127.0.0.1:9/-b")],
        ),
        plain("an empty default", &["streams:\n  cam: rtsp://127.0.0.1:9/${P:}live\n"], &[], &[("cam", U_LIVE)]),
        plain(
            "a variable set and empty answers, the default does not",
            &["streams:\n  cam: rtsp://127.0.0.1:9/${P:no}live\n"],
            &[("P", "")],
            &[("cam", U_LIVE)],
        ),
        plain(
            "two on a line",
            &["streams:\n  cam: rtsp://127.0.0.1:9/${A}/${B}\n"],
            &[("A", "aaaa"), ("B", "bbbb")],
            &[("cam", "rtsp://127.0.0.1:9/***/***")],
        ),
        Case {
            name: "in a key",
            files: &["streams:\n  ${N}: rtsp://127.0.0.1:9/live\n"],
            env: &[("N", "named")],
            credentials: &[],
            go2rtc: &[("***", U_LIVE)],
            oxrtc: Some((
                Some(&[("named", U_LIVE)]),
                "a stream's name is not scrubbed: it is the operator's label, in every route and listing",
            )),
        },
        plain(
            "in a double-quoted string",
            &["streams:\n  cam: \"rtsp://127.0.0.1:9/${P}\"\n"],
            &[("P", "live")],
            &[("cam", U_MASKED)],
        ),
        plain(
            "in a single-quoted string",
            &["streams:\n  cam: 'rtsp://127.0.0.1:9/${P}'\n"],
            &[("P", "live")],
            &[("cam", U_MASKED)],
        ),
        plain(
            "in a comment",
            &["# the password is ${SECRET}\nstreams:\n  cam: rtsp://127.0.0.1:9/live\n"],
            &[("SECRET", "hunter2")],
            &[("cam", U_LIVE)],
        ),
        plain(
            "in a folded block scalar",
            &["streams:\n  cam: >-\n    rtsp://127.0.0.1:9/${P}\n"],
            &[("P", "live")],
            &[("cam", U_MASKED)],
        ),
        plain(
            "in the env section of the same file",
            &["env:\n  P: live\nstreams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            &[],
            &[("cam", U_MASKED)],
        ),
        plain(
            "the env section before the process",
            &["env:\n  P: live\nstreams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            &[("P", "process")],
            &[("cam", U_MASKED)],
        ),
        plain(
            "the env section of an earlier file serves a later one",
            &["env:\n  P: live\n", "streams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            &[],
            &[("cam", U_MASKED)],
        ),
        plain(
            "a name with a dot",
            &["streams:\n  cam: rtsp://127.0.0.1:9/${my.name}\n"],
            &[("my.name", "live")],
            &[("cam", U_MASKED)],
        ),
        plain(
            "a value with a space and a quote stays in its URL",
            &["streams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            &[("P", "a b'c")],
            &[("cam", U_MASKED)],
        ),
        Case {
            name: "a credential file",
            files: &["streams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            env: &[],
            credentials: &[("P", "live\n")],
            go2rtc: &[("cam", U_MASKED)],
            oxrtc: None,
        },
        Case {
            name: "a credential file before the process",
            files: &["streams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            env: &[("P", "process")],
            credentials: &[("P", "live")],
            go2rtc: &[("cam", U_MASKED)],
            oxrtc: None,
        },
        Case {
            name: "the env section before a credential file",
            files: &["env:\n  P: live\nstreams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            env: &[],
            credentials: &[("P", "credential")],
            go2rtc: &[("cam", U_MASKED)],
            oxrtc: None,
        },
        Case {
            name: "a name that climbs out of the credentials directory",
            files: &["streams:\n  cam: rtsp://127.0.0.1:9/${../outside}\n"],
            env: &[],
            credentials: &[("../outside", "stolen")],
            go2rtc: &[("cam", U_MASKED)],
            oxrtc: Some((
                Some(&[("cam", "rtsp://127.0.0.1:9/${../outside}")]),
                "a name is 1 to 128 of A-Za-z0-9_.- and never `..`: go2rtc joins the path and reads it",
            )),
        },
        Case {
            name: "a value that adds a key",
            files: &["streams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            env: &[("P", "live\n  other: rtsp://127.0.0.1:9/injected")],
            credentials: &[],
            go2rtc: &[("cam", U_LIVE), ("other", "rtsp://127.0.0.1:9/injected")],
            oxrtc: Some((None, "a line break outside a block scalar is refused with its line, never pasted in")),
        },
        Case {
            name: "a value that closes the scalar",
            files: &["streams:\n  cam: rtsp://127.0.0.1:9/${P}\nlog:\n  level: info\n"],
            env: &[("P", "live # c")],
            credentials: &[],
            go2rtc: &[("cam", "rtsp://127.0.0.1:9/live")],
            oxrtc: Some((
                Some(&[("cam", U_MASKED)]),
                "the scalar is re-emitted quoted: a value is exactly the text it stands for",
            )),
        },
        Case {
            name: "a value shorter than four bytes",
            files: &["streams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            env: &[("P", "ab")],
            credentials: &[],
            go2rtc: &[("cam", U_MASKED)],
            oxrtc: Some((
                Some(&[("cam", "rtsp://127.0.0.1:9/ab")]),
                "a value under 4 bytes is not hidden wherever it appears: `ab` hidden from every message would say nothing and spoil them",
            )),
        },
        plain(
            "a text with a multibyte character",
            &["streams:\n  cam: rtsp://127.0.0.1:9/${P}\n"],
            &[("P", "caf\u{e9}")],
            &[("cam", U_MASKED)],
        ),
    ]
}

fn get(port: u16, auth: bool, path: &str) -> Option<String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let login = if auth {
        let pair = base64::engine::general_purpose::STANDARD.encode(format!("{API_USER}:{API_PASS}"));
        format!("Authorization: Basic {pair}\r\n")
    } else {
        String::new()
    };
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{login}Connection: close\r\n\r\n").ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n")?;
    head.starts_with("HTTP/1.1 200").then(|| body.to_owned())
}

/// What `/api/streams` lists, as name and producer addresses.
fn listing(port: u16, auth: bool) -> Option<Listing> {
    let body = get(port, auth, "/api/streams")?;
    let json: serde_json::Value = serde_json::from_str(&body).ok()?;
    let mut out = Listing::new();
    for (name, stream) in json.as_object()? {
        let urls = stream["producers"]
            .as_array()
            .map(|p| p.iter().filter_map(|p| p["url"].as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        out.insert(name.clone(), urls);
    }
    Some(out)
}

struct Guard(Option<Child>);

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Runs `command` and says what `/api/streams` of `port` answers, or that the
/// process left first.
fn serve(mut command: Command, port: u16, auth: bool) -> Outcome {
    let child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let mut guard = Guard(Some(child));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(found) = listing(port, auth) {
            return Outcome::Lists(found);
        }
        if let Some(child) = guard.0.as_mut()
            && child.try_wait().unwrap().is_some()
        {
            return Outcome::Refuses;
        }
        assert!(Instant::now() < deadline, "no answer on port {port}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn write_files(dir: &Path, case: &Case) -> (Vec<PathBuf>, Option<PathBuf>) {
    let paths = case
        .files
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let path = dir.join(format!("case{i}.yaml"));
            std::fs::write(&path, text).unwrap();
            path
        })
        .collect();
    let credentials = (!case.credentials.is_empty()).then(|| {
        let creds = dir.join("credentials");
        std::fs::create_dir_all(&creds).unwrap();
        for (name, content) in case.credentials {
            let target = creds.join(name);
            std::fs::write(&target, content).unwrap();
        }
        creds
    });
    (paths, credentials)
}

fn run_go2rtc(binary: &Path, case: &Case, dir: &Path) -> Outcome {
    let port = Ports::free().api;
    let base = dir.join("g-base.yaml");
    std::fs::write(
        &base,
        format!("api:\n  listen: \"127.0.0.1:{port}\"\nrtsp:\n  listen: \"\"\nwebrtc:\n  listen: \"\"\nsrtp:\n  listen: \"\"\n"),
    )
    .unwrap();
    let (files, credentials) = write_files(dir, case);
    let mut command = Command::new(binary);
    command.current_dir(dir).arg("-config").arg(&base);
    for file in &files {
        command.arg("-config").arg(file);
    }
    for (name, value) in case.env {
        command.env(name, value);
    }
    if let Some(credentials) = credentials {
        command.env("CREDENTIALS_DIRECTORY", credentials);
    }
    serve(command, port, false)
}

fn run_oxrtc(case: &Case, dir: &Path) -> Outcome {
    let ports = Ports::free();
    let base = dir.join("o-base.yaml");
    std::fs::write(
        &base,
        format!(
            "api:\n  listen: \"127.0.0.1:{}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\nrtsp:\n  listen: \"127.0.0.1:{}\"\nwebrtc:\n  listen: \"127.0.0.1:{}\"\n  candidates: []\n",
            ports.api, ports.rtsp, ports.webrtc
        ),
    )
    .unwrap();
    let (files, credentials) = write_files(dir, case);
    let mut command = Command::new(env!("CARGO_BIN_EXE_oxrtc"));
    command.current_dir(dir).arg("-c").arg(&base);
    for file in &files {
        command.arg("-c").arg(file);
    }
    for (name, value) in case.env {
        command.env(name, value);
    }
    if let Some(credentials) = credentials {
        command.env("CREDENTIALS_DIRECTORY", credentials);
    }
    serve(command, ports.api, true)
}

fn listed(rows: &[(&str, &str)]) -> Outcome {
    Outcome::Lists(rows.iter().map(|(n, u)| ((*n).to_owned(), vec![(*u).to_owned()])).collect())
}

#[test]
fn oxrtc_substitutes_as_go2rtc_does_and_differs_only_where_it_says_so() {
    let Some(binary) = std::env::var_os("OXRTC_GO2RTC").map(PathBuf::from).filter(|p| p.is_file()) else {
        assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "OXRTC_GO2RTC not found: a skip is a failure here");
        eprintln!("SKIP: OXRTC_GO2RTC not found");
        return;
    };
    let mut told = Vec::new();
    for case in cases() {
        let dir = temp_dir("expand-go2rtc");
        let theirs = run_go2rtc(&binary, &case, &dir);
        if std::env::var_os("OXRTC_DUMP").is_some() {
            eprintln!("DUMP {}\n  go2rtc {theirs:?}\n  oxrtc  {:?}", case.name, run_oxrtc(&case, &dir));
            continue;
        }
        assert_eq!(theirs, listed(case.go2rtc), "go2rtc, {}", case.name);
        let ours = run_oxrtc(&case, &dir);
        match case.oxrtc {
            None => assert_eq!(ours, theirs, "oxrtc, {}", case.name),
            Some((rows, why)) => {
                let expected = rows.map_or(Outcome::Refuses, listed);
                assert_eq!(ours, expected, "oxrtc, {}: {why}", case.name);
                told.push(format!("{}: {why}", case.name));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert_eq!(told.len(), 5, "the divergences are five, each with its reason: {told:#?}");
}
