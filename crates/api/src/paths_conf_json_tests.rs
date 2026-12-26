use serde_json::{Value as Json, json};

use super::*;
use crate::config::PathPartial;

const DAY: i64 = 86_400_000_000_000;
const HOUR: i64 = 3_600_000_000_000;
const MINUTE: i64 = 60_000_000_000;
const SECOND: i64 = 1_000_000_000;

fn golden(name: &str) -> Json {
    let path = format!("{}/tests/data/paths_api/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn body(value: &Json) -> Result<PathPartial, String> {
    read_body(value.to_string().as_bytes(), None)
}

#[test]
fn durations_are_written_as_mediamtx_1_21_3_writes_them() {
    // Each row was answered by `GET /v3/config/paths/get/<name>` after the value was set.
    let rows: [(i64, &str); 12] = [
        (0, ""),
        (10 * SECOND, "10s"),
        (SECOND + SECOND / 2, "1.5s"),
        (90 * MINUTE, "1h30m0s"),
        (HOUR, "1h0m0s"),
        (HOUR + 30 * MINUTE + 5 * SECOND, "1h30m5s"),
        (DAY, "1d"),
        (2 * DAY, "2d"),
        (36 * HOUR, "1d12h0m0s"),
        (2 * DAY + 12 * HOUR, "2d12h0m0s"),
        (500_000_000, "500ms"),
        (-2 * DAY, "-2d"),
    ];
    for (ns, text) in rows {
        assert_eq!(duration_text(ns), text, "{ns} ns");
    }
}

#[test]
fn go_prints_the_small_durations() {
    assert_eq!(go_duration(0), "0s");
    assert_eq!(go_duration(42), "42ns");
    assert_eq!(go_duration(1_500), "1.5\u{b5}s");
    assert_eq!(go_duration(100_000_000), "100ms");
    assert_eq!(go_duration(61 * SECOND), "1m1s");
    assert_eq!(go_duration(-SECOND), "-1s");
}

#[test]
fn sizes_are_written_as_bytefmt_writes_them() {
    let kib = 1024_u64;
    let rows: [(u64, &str); 13] = [
        (0, "0B"),
        (1, "1B"),
        (999, "999B"),
        (kib, "1K"),
        (1023 * kib, "1023K"),
        (1025 * kib, "1M"),
        (1500 * kib, "1.5M"),
        (50 * kib * kib, "50M"),
        (1_310_720, "1.2M"),
        (1_234_567, "1.2M"),
        (3 * kib * kib * kib, "3G"),
        (kib * kib * kib * kib, "1T"),
        (100 * kib.pow(5), "100P"),
    ];
    for (bytes, text) in rows {
        assert_eq!(size_text(bytes), text, "{bytes} bytes");
    }
}

#[test]
fn the_golden_body_reads_and_writes_back_the_golden_answer() {
    // Recorded from MediaMTX 1.21.3: the body of a `replace`, then its `get`.
    let partial = body(&golden("config_body.json")).unwrap_or_else(|e| panic!("{e}"));
    let shown = conf_json("golden", &PathPartial::default(), &partial);
    let want = golden("config_get.json");
    let (Json::Object(shown), Json::Object(want)) = (shown, want) else { panic!("not objects") };
    let extra: Vec<&String> = shown.keys().filter(|k| !want.contains_key(*k)).collect();
    let missing: Vec<&String> = want.keys().filter(|k| !shown.contains_key(*k)).collect();
    assert!(missing.is_empty(), "keys MediaMTX writes that oxrtc does not: {missing:?}");
    for (key, value) in &want {
        assert_eq!(shown.get(key), Some(value), "{key}");
    }
    // oxrtc's own additions are the only extra keys.
    let mut extra: Vec<&str> = extra.iter().map(|k| k.as_str()).collect();
    extra.sort_unstable();
    assert_eq!(extra, ["allowCaptureInHost", "captureHosts", "maxDynamic", "sources"]);
}

#[test]
fn the_defaults_are_the_defaults_mediamtx_answers() {
    let shown = conf_json("", &PathPartial::default(), &PathPartial::default());
    let Json::Object(want) = golden("config_defaults.json") else { panic!("not an object") };
    for (key, value) in &want {
        assert_eq!(shown.get(key), Some(value), "{key}");
    }
}

#[test]
fn a_type_that_is_not_the_keys_is_refused_in_gos_words() {
    let refusals: [(Json, &str); 8] = [
        (json!({"maxReaders": "x"}), "json: cannot unmarshal string into Go value of type int"),
        (json!({"maxReaders": 2.5}), "json: cannot unmarshal number 2.5 into Go value of type int"),
        (json!({"sourceOnDemand": "yes"}), "json: cannot unmarshal string into Go value of type bool"),
        (json!({"sourceOnDemandCloseAfter": 10}), "json: cannot unmarshal number into Go value of type string"),
        (json!({"rtspUDPSourcePortRange": "x"}), "json: cannot unmarshal string into Go value of type []uint"),
        (json!({"maxReader": 1}), "json: unknown field \"maxReader\""),
        (json!([]), "json: cannot unmarshal array into Go value of type map[string]jsontext.Value"),
        (json!({"source": true}), "json: cannot unmarshal bool into Go value of type string"),
    ];
    for (value, words) in refusals {
        assert_eq!(body(&value).unwrap_err(), words, "{value}");
    }
    assert_eq!(read_body(b"", None).unwrap_err(), "unexpected end of JSON input");
    assert_eq!(read_body(b"{\"maxReaders\":1", None).unwrap_err(), "unexpected end of JSON input");
}

#[test]
fn null_and_name_give_nothing_and_a_null_body_is_empty() {
    assert!(body(&json!({"name": "zzz", "maxReaders": null})).unwrap_or_else(|e| panic!("{e}")).is_empty());
    assert!(read_body(b"null", None).unwrap_or_else(|e| panic!("{e}")).is_empty());
}

#[test]
fn a_value_the_file_refuses_is_refused_without_being_quoted() {
    let error = body(&json!({"source": "nope://u:hunter2@h/x"})).unwrap_err_or_default();
    assert!(!error.contains("hunter2"), "{error}");
    let error = body(&json!({"rtspTransport": "carrier-pigeon"})).unwrap_err();
    assert!(error.contains("rtspTransport") && !error.contains("carrier-pigeon"), "{error}");
}

trait OrDefault {
    fn unwrap_err_or_default(self) -> String;
}

impl OrDefault for Result<PathPartial, String> {
    fn unwrap_err_or_default(self) -> String {
        self.err().unwrap_or_default()
    }
}

#[test]
fn a_secret_is_never_shown_and_comes_back_when_sent_as_shown() {
    let first = body(&json!({
        "source": "rtsp://admin:hunter2@camera.local/x",
        "srtReadPassphrase": "0123456789abcdef",
        "whepBearerToken": "tok-secret",
        "forward": [{"dest": "rtmp://u:pw@host/live/key", "whipBearerToken": "bearer-secret"}],
    }))
    .unwrap_or_else(|e| panic!("{e}"));
    let shown = conf_json("cam", &PathPartial::default(), &first);
    let text = shown.to_string();
    for secret in ["hunter2", "0123456789abcdef", "tok-secret", "pw@", "bearer-secret"] {
        assert!(!text.contains(secret), "{secret} is shown in {text}");
    }
    assert_eq!(shown["srtReadPassphrase"], "<redacted>");
    assert_eq!(shown["whepBearerToken"], "<redacted>");
    assert_eq!(shown["forward"][0]["whipBearerToken"], "<redacted>");
    // The shown object, sent back as it is, changes no secret.
    let echo = read_body(shown.to_string().as_bytes(), Some(&first));
    // `name` and the defaults come along; every secret is the old one.
    let echo = echo.unwrap_or_else(|e| panic!("{e}"));
    for key in ["source", "srtReadPassphrase", "whepBearerToken"] {
        assert_eq!(echo.get(key), first.get(key), "{key}");
    }
    let field = |partial: &PathPartial, name: &str| match partial.get("forward") {
        Some(PathValue::Records(records)) => records
            .first()
            .and_then(|record| record.iter().find(|(k, _)| k == name))
            .and_then(|(_, v)| v.as_text().map(str::to_owned)),
        _ => None,
    };
    for name in ["dest", "whipBearerToken"] {
        assert_eq!(field(&echo, name), field(&first, name), "forward {name}");
        assert!(field(&echo, name).is_some(), "forward {name} is kept");
    }
}

#[test]
fn the_word_for_a_hidden_secret_is_refused_when_there_is_no_secret_to_keep() {
    let error = body(&json!({"srtReadPassphrase": "<redacted>"})).unwrap_err();
    assert!(error.contains("srtReadPassphrase"), "{error}");
}

#[test]
fn a_body_is_bounded() {
    let big = vec![b' '; MAX_BODY_BYTES + 1];
    assert!(read_body(&big, None).unwrap_err().contains("larger"));
}
