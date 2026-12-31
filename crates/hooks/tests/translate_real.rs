//! A translated command line against the program itself: the real `curl` and
//! oxrtc's delivery engine send to the same sink, and the sink must see the
//! same request. The last test does it against MediaMTX 1.21.3 running the
//! line on a real RTSP reader.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oxrtc_hooks::config::Endpoint;
use oxrtc_hooks::engine::Engine;
use oxrtc_hooks::kind::EventKind;
use oxrtc_hooks::section::HooksConfig;
use oxrtc_hooks::translate::{Translated, translate_command};
use oxrtc_hooks::transport::CallerTransport;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::process::Command;

/// A request as the sink read it.
#[derive(Debug, Clone)]
struct Seen {
    line: String,
    headers: BTreeMap<String, String>,
    body: String,
}

#[derive(Clone)]
struct Sink {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Sink {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sink = Self { port: listener.local_addr().unwrap().port(), seen: Arc::default() };
        let seen = sink.seen.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let seen = seen.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..at]).into_owned();
                            let mut lines = head.split("\r\n");
                            let line = lines.next().unwrap_or_default().to_owned();
                            let headers: BTreeMap<String, String> = lines
                                .filter_map(|l| l.split_once(':'))
                                .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_owned()))
                                .collect();
                            let want = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
                            if buf.len() >= at + 4 + want {
                                let body = String::from_utf8_lossy(&buf[at + 4..at + 4 + want]).into_owned();
                                seen.lock().unwrap().push(Seen { line, headers, body });
                                let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await;
                                buf.drain(..at + 4 + want);
                                continue;
                            }
                        }
                        match socket.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                });
            }
        });
        sink
    }

    async fn wait(&self, count: usize) -> Vec<Seen> {
        let limit = Instant::now() + Duration::from_secs(30);
        loop {
            let seen = self.seen.lock().unwrap().clone();
            if seen.len() >= count {
                return seen;
            }
            assert!(Instant::now() < limit, "the sink saw {} of {count} requests", seen.len());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// The request oxrtc sends for a command line on an event with `data`.
async fn from_oxrtc(sink: &Sink, line: &str, kind: EventKind, data: Value) -> Seen {
    let Translated::Hook(rule) = translate_command("runOnRead", line) else { panic!("{line}") };
    let mut raw = rule.endpoint;
    raw.events = Some(vec![kind.name().to_owned()]);
    let config = HooksConfig { endpoints: vec![Endpoint::build("t", raw).unwrap()], ..HooksConfig::default() };
    let env = config.resolve_env(&|_| None).unwrap();
    let transport = Arc::new(CallerTransport::build(&config.endpoints, "oxrtc-test").unwrap());
    let engine = Engine::start(&config, env, transport, "9.9.9").unwrap();
    let before = sink.seen.lock().unwrap().len();
    engine.emit_kind(kind, Some("cam1"), data);
    let seen = sink.wait(before + 1).await;
    engine.shutdown(Duration::from_secs(1)).await;
    seen[before].clone()
}

async fn from_curl(sink: &Sink, args: &[String]) -> Seen {
    let before = sink.seen.lock().unwrap().len();
    let status = Command::new("curl").args(args).stdout(Stdio::null()).status().await.unwrap();
    assert!(status.success(), "curl {args:?}: {status}");
    sink.wait(before + 1).await[before].clone()
}

/// What the line itself decides: the request line, the headers it names, the
/// content type and the body. Each program's own `User-Agent`, `Accept`,
/// connection headers and oxrtc's `webhook-*` are not the line's.
fn decided(seen: &Seen, headers: &[&str]) -> (String, Vec<Option<String>>, String) {
    let named = headers.iter().map(|h| seen.headers.get(*h).cloned()).collect();
    (seen.line.clone(), named, seen.body.clone())
}

#[tokio::test]
async fn the_translated_lines_send_what_curl_sends() {
    let sink = Sink::start().await;
    // (the line as MediaMTX would hold it, the argument list MediaMTX would
    // hand curl after splitting and expanding it, the headers it names)
    let cases: [(&str, &[&str], &[&str]); 9] = [
        ("curl -s PORT/hook?path=$MTX_PATH&t=$MTX_READER_TYPE", &["-s", "PORT/hook?path=cam1&t=rtspSession"], &[]),
        ("curl -X PUT 'PORT/a/b'", &["-X", "PUT", "PORT/a/b"], &["content-type"]),
        ("curl -XPOST PORT/x", &["-XPOST", "PORT/x"], &["content-type"]),
        ("curl -d p=$MTX_PATH -d \"q=a b\" PORT/x", &["-d", "p=cam1", "-d", "q=a b", "PORT/x"], &["content-type"]),
        (
            "curl -H 'Content-Type: application/json' -d '{\"p\":\"$MTX_PATH\",\"n\":[1]}' PORT/x",
            &["-H", "Content-Type: application/json", "-d", "{\"p\":\"cam1\",\"n\":[1]}", "PORT/x"],
            &["content-type"],
        ),
        ("curl --json '{\"a\":1}' PORT/x", &["--json", "{\"a\":1}", "PORT/x"], &["content-type", "accept"]),
        (
            "curl -H 'X-Path: $MTX_PATH' -H\"X-B:two words\" PORT/x",
            &["-H", "X-Path: cam1", "-HX-B:two words", "PORT/x"],
            &["x-path", "x-b"],
        ),
        ("curl -sS --data-raw @literal PORT/é", &["-sS", "--data-raw", "@literal", "PORT/%C3%A9"], &["content-type"]),
        ("curl -g PORT/i[1]#never", &["-g", "PORT/i[1]"], &[]),
    ];
    let base = format!("http://127.0.0.1:{}", sink.port);
    for (line, args, headers) in cases {
        let line = line.replace("PORT", &base);
        let args: Vec<String> = args.iter().map(|a| a.replace("PORT", &base)).collect();
        let curl = from_curl(&sink, &args).await;
        let data = json!({"reader_type": "rtspSession"});
        let oxrtc = from_oxrtc(&sink, &line, EventKind::ReaderStarted, data).await;
        assert_eq!(decided(&oxrtc, headers), decided(&curl, headers), "{line}");
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// The names and values of a request's query, in order.
fn query(line: &str) -> (String, Vec<(String, String)>) {
    let target = line.split(' ').nth(1).unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let pairs = query.split('&').filter_map(|p| p.split_once('=')).map(|(a, b)| (a.to_owned(), b.to_owned()));
    (path.to_owned(), pairs.collect())
}

/// MediaMTX runs the line when a real reader starts on a real RTSP stream;
/// oxrtc sends the translated rule on the same event.
#[tokio::test]
#[ignore = "needs MediaMTX (OXRTC_MEDIAMTX) and ffmpeg"]
async fn mediamtx_running_the_line_and_oxrtc_translating_it_reach_the_sink_alike() {
    let mediamtx = std::env::var("OXRTC_MEDIAMTX").expect("OXRTC_MEDIAMTX names the binary");
    let sink = Sink::start().await;
    let line = format!(
        "curl -s \"http://127.0.0.1:{}/hook?path=$MTX_PATH&type=$MTX_READER_TYPE&id=$MTX_READER_ID\"",
        sink.port
    );
    let port = free_port();
    let dir = std::env::temp_dir().join(format!("oxrtc-hooks-mtx-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let conf = dir.join("mediamtx.yml");
    let yaml = format!(
        "rtspAddress: 127.0.0.1:{port}\nrtspTransports: [tcp]\nrtmp: no\nhls: no\nwebrtc: no\nsrt: no\nmoq: no\n\
         paths:\n  cam1:\n    runOnRead: {}\n",
        serde_json::to_string(&line).unwrap()
    );
    std::fs::write(&conf, yaml).unwrap();
    let mut server = Command::new(mediamtx).arg(&conf).kill_on_drop(true).stdout(Stdio::null()).spawn().unwrap();
    let url = format!("rtsp://127.0.0.1:{port}/cam1");
    let limit = Instant::now() + Duration::from_secs(20);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < limit && server.try_wait().unwrap().is_none(), "MediaMTX did not start");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let quiet = ["-hide_banner", "-loglevel", "error", "-rtsp_transport", "tcp"];
    let source = ["-re", "-f", "lavfi", "-i", "testsrc=size=160x120:rate=10"];
    let mut publisher = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error"])
        .args(source)
        .args(["-c:v", "libx264", "-g", "10", "-f", "rtsp", "-rtsp_transport", "tcp", &url])
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    // The path exists once the publisher is in: the reader is tried until then.
    let limit = Instant::now() + Duration::from_secs(20);
    loop {
        let read = Command::new("ffmpeg")
            .args(quiet)
            .args(["-i", &url, "-frames:v", "3", "-f", "null", "-"])
            .stderr(Stdio::null())
            .status()
            .await
            .unwrap();
        if read.success() {
            break;
        }
        assert!(Instant::now() < limit, "no reader could read");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let theirs = sink.wait(1).await[0].clone();
    publisher.kill().await.unwrap();
    server.kill().await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let data = json!({"reader_type": "rtspSession", "reader_id": "our-reader"});
    let ours = from_oxrtc(&sink, &line, EventKind::ReaderStarted, data).await;
    eprintln!("MediaMTX: {}\noxrtc:    {}", theirs.line, ours.line);
    let (their_path, their_query) = query(&theirs.line);
    let (our_path, our_query) = query(&ours.line);
    assert_eq!(theirs.line.split(' ').next(), ours.line.split(' ').next());
    assert_eq!(their_path, our_path);
    let names = |q: &[(String, String)]| q.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&their_query), names(&our_query));
    // The path and the reader type are spelled alike; the ids are each server's own.
    assert_eq!(their_query[..2], our_query[..2]);
    assert_eq!((theirs.body.as_str(), ours.body.as_str()), ("", ""));
}
