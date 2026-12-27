//! `log.format` and `log.time` on the built binary, the real path (F22LG2):
//! the binary's stdout read as a collector would (a JSON parser line by
//! line, the level as the second word of the text line), through a start, a
//! stream change over the API and a source that cannot be reached, with a
//! credential in the source's address that must show in no line.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;

const SECRET: &str = "pw-never-in-a-log-9";

fn config(ports: &Ports, log: &str) -> String {
    format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n  \
         allow_config_write: true\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         log:\n{log}",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
    )
}

/// Starts the binary on `log`, makes it say something (a stream set with a
/// credential, an unauthenticated request) and returns its stdout lines.
async fn run(name: &str, log: &str) -> Vec<String> {
    let dir = temp_dir(name);
    let ports = Ports::free();
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, config(&ports, log)).unwrap();
    let mut oxrtc = Oxrtc::start(&path);
    let api = ports.api();
    wait_healthy(api).await;
    let target = format!("/api/streams?name=cam&src=rtsp://admin:{SECRET}@127.0.0.1:1/live");
    let reply = Request::new("PUT", &target).auth(API_USER, API_PASS).send(api).await;
    assert!(reply.status < 300, "{}", reply.text());
    assert_eq!(Request::new("GET", "/api/streams").send(api).await.status, 401);
    tokio::time::sleep(Duration::from_millis(700)).await;
    let lines = oxrtc.log();
    let _ = oxrtc.child.kill().await;
    let _ = std::fs::remove_dir_all(&dir);
    lines
}

fn now_ms() -> u64 {
    u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap()
}

/// Whether `line` writes exactly `keys`, in this order (a JSON parser's map
/// is sorted: the order is read off the text).
fn keys_in_order(line: &str, keys: &[&str]) -> bool {
    let mut at = 0;
    for key in keys {
        match line[at..].find(&format!("\"{key}\":")) {
            Some(found) => at += found + key.len(),
            None => return false,
        }
    }
    true
}

/// The lines of a JSON run: every one of them, the first included (the
/// file's layout is in force before the version line is written).
fn json_lines(lines: &[String]) -> Vec<serde_json::Map<String, serde_json::Value>> {
    assert!(!lines.is_empty(), "no line at all");
    lines
        .iter()
        .map(|l| match serde_json::from_str::<serde_json::Value>(l) {
            Ok(serde_json::Value::Object(map)) => map,
            other => panic!("{l}: {other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn json_lines_are_go2rtcs_with_a_module_and_every_one_parses() {
    let lines = run("log-format-json", "  level: debug\n  format: json\n").await;
    let parsed = json_lines(&lines);
    let listen = parsed.iter().find(|m| m["message"] == "[api] listen").unwrap_or_else(|| panic!("{lines:#?}"));
    // go2rtc 1.9.15's line, `{"level":"info","addr":..,"time":..,"message":"[api] listen"}`,
    // key for key and in its order, with `module` after `time`.
    assert_eq!(listen.len(), 5, "{listen:?}");
    let raw = lines.iter().find(|l| l.contains("\"message\":\"[api] listen\"")).unwrap();
    assert!(raw.starts_with("{\"level\":\"info\",\"addr\":"), "{raw}");
    assert!(keys_in_order(raw, &["level", "addr", "time", "module", "message"]), "{raw}");
    assert_eq!((listen["level"].as_str(), listen["module"].as_str()), (Some("info"), Some("api")));
    assert!(listen["addr"].is_string());
    let time = listen["time"].as_u64().expect("`time` is a number of milliseconds");
    assert!(now_ms().abs_diff(time) < 30_000, "{time} against {}", now_ms());
    for line in &parsed {
        for key in ["level", "time", "module", "message"] {
            assert!(line.contains_key(key), "{line:?} has no {key}");
        }
        assert!(["trace", "debug", "info", "warn", "error"].contains(&line["level"].as_str().unwrap()), "{line:?}");
        let module = line["module"].as_str().unwrap();
        assert!(line["message"].as_str().unwrap().starts_with(&format!("[{module}] ")), "{line:?}");
    }
    assert!(parsed.iter().any(|m| m["message"].as_str().unwrap().contains("stream")), "a stream change is said");
    assert!(!lines.join("\n").contains(SECRET), "the credential of a source is in a line: {lines:#?}");
}

#[tokio::test]
async fn jsonl_lines_are_mediamtxs_structured_lines() {
    let lines = run("log-format-jsonl", "  level: debug\n  format: jsonl\n").await;
    let parsed = json_lines(&lines);
    let listen = parsed.iter().find(|m| m["message"].as_str().unwrap().starts_with("[API] listen")).unwrap();
    let raw = lines.iter().find(|l| l.contains("[API] listen")).unwrap();
    assert!(raw.starts_with("{\"timestamp\":\""), "{raw}");
    assert!(keys_in_order(raw, &["timestamp", "level", "message"]), "{raw}");
    assert_eq!(listen.len(), 3, "{listen:?}");
    assert_eq!(listen["level"], "INF");
    let at: jiff::Timestamp = listen["timestamp"].as_str().unwrap().parse().expect("RFC 3339");
    let now = jiff::Timestamp::now();
    assert!((now.as_millisecond() - at.as_millisecond()).abs() < 30_000, "{at} against {now}");
    for line in &parsed {
        assert_eq!(line.len(), 3, "{line:?}");
        assert!(["TRC", "DEB", "INF", "WAR", "ERR"].contains(&line["level"].as_str().unwrap()), "{line:?}");
    }
    assert!(!lines.join("\n").contains(SECRET), "{lines:#?}");
}

#[tokio::test]
async fn a_pipe_gets_plain_text_and_a_named_colour_is_painted() {
    // The empty `log.format` on a pipe: no colour (go2rtc's `format: ""` is
    // the same on a terminal-less run), the level the second word.
    let plain = run("log-format-auto", "  level: debug\n").await;
    assert!(plain.iter().all(|l| !l.contains('\u{1b}')), "{plain:#?}");
    assert!(plain.iter().all(|l| go2rtc_shaped(l)), "{plain:#?}");
    // `format: color` is taken on a pipe too, as go2rtc's is.
    let painted = run("log-format-color", "  level: debug\n  format: color\n").await;
    let listen = painted.iter().find(|l| l.contains("[api] listen")).unwrap_or_else(|| panic!("{painted:#?}"));
    assert!(listen.contains("\u{1b}[32mINF\u{1b}[0m"), "{listen:?}");
    assert!(listen.starts_with("\u{1b}[90m"), "the time is dark grey: {listen:?}");
}

#[tokio::test]
async fn log_time_picks_the_number_or_the_string_of_a_line() {
    let micro = json_lines(&run("log-time-micro", "  format: json\n  time: UNIXMICRO\n").await);
    let at = micro.last().unwrap()["time"].as_u64().unwrap();
    assert!(now_ms().abs_diff(at / 1000) < 30_000, "{at}");
    let rfc = json_lines(&run("log-time-rfc", "  format: json\n  time: RFC3339\n").await);
    let text = rfc.last().unwrap()["time"].as_str().unwrap().to_owned();
    assert!(text.parse::<jiff::Timestamp>().is_ok(), "{text}");
    let none = json_lines(&run("log-time-none", "  format: json\n  time: \"\"\n").await);
    assert!(none.iter().all(|l| !l.contains_key("time")), "{none:?}");
    // The text line shows its own clock until `log.time` says otherwise, and
    // then the number is the first word.
    let numbered = run("log-time-text", "  time: UNIXMS\n").await;
    let listen = numbered.iter().find(|l| l.contains("[api] listen")).unwrap();
    let first = listen.split(' ').next().unwrap();
    assert!(now_ms().abs_diff(first.parse().unwrap_or(0)) < 30_000, "{listen}");
}

#[tokio::test]
async fn a_format_that_is_not_one_is_said_and_the_text_line_stands() {
    let lines = run("log-format-unknown", "  format: xml\n  time: \"15:04:05\"\n").await;
    assert!(
        lines.iter().any(|l| l.contains("log.format \"xml\" is not a format: text, color, json, jsonl")),
        "{lines:#?}"
    );
    assert!(lines.iter().any(|l| l.contains("log.time \"15:04:05\" is not a time: UNIXMS")), "{lines:#?}");
    assert!(lines.iter().all(|l| go2rtc_shaped(l)), "{lines:#?}");
}
