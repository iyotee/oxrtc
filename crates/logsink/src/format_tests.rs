#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::fuzzing::{Json, parse_object};

fn stamp() -> Stamp {
    // 2026-12-14T16:36:28.429Z, shown in UTC+1.
    Stamp { unix_nanos: 1_797_266_188_429_000_000, offset_seconds: 3600 }
}

fn event<'a>(level: Level, module: &'a str, message: &'a str, fields: &'a [(&'a str, String)]) -> Event<'a> {
    Event { level, module, message, fields }
}

/// The line read back by the harness's independent reader: key to value.
fn read(line: &str) -> std::collections::BTreeMap<String, String> {
    let pairs = parse_object(line).unwrap_or_else(|e| panic!("{e}: {line}"));
    let map: std::collections::BTreeMap<String, String> = pairs
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                match v {
                    Json::Str(s) => s.clone(),
                    Json::Num(n) => n.clone(),
                },
            )
        })
        .collect();
    assert_eq!(map.len(), pairs.len(), "a duplicate key: {line}");
    map
}

fn listen() -> Vec<(&'static str, String)> {
    vec![("addr", "127.0.0.1:60287".to_owned())]
}

#[test]
fn the_text_line_is_go2rtcs_console_line() {
    let fields = listen();
    let line = text(TimeStyle::Default, stamp(), &event(Level::INFO, "rtsp", "listen", &fields), &unscrubbed);
    assert_eq!(line, "17:36:28.429 INF [rtsp] listen addr=127.0.0.1:60287");
}

#[test]
fn no_time_leaves_the_level_first_as_go2rtcs_empty_time_does() {
    let line = text(TimeStyle::None, stamp(), &event(Level::WARN, "app", "x", &[]), &unscrubbed);
    assert_eq!(line, "WRN [app] x");
}

#[test]
fn a_number_or_rfc3339_time_replaces_the_clock_of_the_text_line() {
    let e = event(Level::INFO, "app", "x", &[]);
    assert_eq!(text(TimeStyle::UnixMs, stamp(), &e, &unscrubbed), "1797266188429 INF [app] x");
    assert_eq!(text(TimeStyle::Rfc3339, stamp(), &e, &unscrubbed), "2026-12-14T17:36:28.429+01:00 INF [app] x");
}

#[test]
fn the_colour_line_is_go2rtcs_byte_for_byte() {
    // `go2rtc -c log.format=color`, measured: the time dark grey, the level
    // green, the message bold, the field name cyan.
    let fields = listen();
    let line = color(TimeStyle::Default, stamp(), &event(Level::INFO, "rtsp", "listen", &fields), &unscrubbed);
    assert_eq!(
        line,
        "\u{1b}[90m17:36:28.429\u{1b}[0m \u{1b}[32mINF\u{1b}[0m \u{1b}[1m[rtsp] listen\u{1b}[0m \u{1b}[36maddr=\u{1b}[0m127.0.0.1:60287"
    );
}

#[test]
fn the_levels_are_painted_as_go2rtc_paints_them() {
    let paint = |level| color(TimeStyle::None, stamp(), &event(level, "a", "m", &[]), &unscrubbed);
    assert!(paint(Level::TRACE).starts_with("\u{1b}[34mTRC\u{1b}[0m "));
    assert!(paint(Level::DEBUG).starts_with("DBG "), "debug is not painted");
    assert!(paint(Level::WARN).starts_with("\u{1b}[33mWRN"));
    assert!(paint(Level::ERROR).starts_with("\u{1b}[31mERR"));
}

#[test]
fn the_json_line_is_go2rtcs_with_the_module_added() {
    // go2rtc 1.9.15: {"level":"info","addr":"127.0.0.1:60287","time":1797266188429,"message":"[rtsp] listen"}
    let fields = listen();
    let line = json(TimeStyle::Default, stamp(), &event(Level::INFO, "rtsp", "listen", &fields), &unscrubbed);
    assert_eq!(
        line,
        r#"{"level":"info","addr":"127.0.0.1:60287","time":1797266188429,"module":"rtsp","message":"[rtsp] listen"}"#
    );
    let without_module = line.replace(r#""module":"rtsp","#, "");
    assert_eq!(
        without_module,
        r#"{"level":"info","addr":"127.0.0.1:60287","time":1797266188429,"message":"[rtsp] listen"}"#
    );
}

#[test]
fn the_json_time_follows_log_time() {
    let e = event(Level::INFO, "a", "m", &[]);
    assert!(json(TimeStyle::UnixMicro, stamp(), &e, &unscrubbed).contains(r#""time":1797266188429000,"#));
    assert!(json(TimeStyle::UnixNano, stamp(), &e, &unscrubbed).contains(r#""time":1797266188429000000,"#));
    assert!(json(TimeStyle::Rfc3339, stamp(), &e, &unscrubbed).contains(r#""time":"2026-12-14T17:36:28.429+01:00","#));
    assert!(!json(TimeStyle::None, stamp(), &e, &unscrubbed).contains("\"time\""));
}

#[test]
fn a_field_named_like_a_key_of_the_line_is_prefixed_and_a_repeat_is_dropped() {
    let fields = vec![
        ("level", "1".to_owned()),
        ("time", "2".to_owned()),
        ("message", "3".to_owned()),
        ("module", "4".to_owned()),
        ("field_level", "5".to_owned()),
        ("n", "6".to_owned()),
        ("n", "7".to_owned()),
    ];
    let line = json(TimeStyle::Default, stamp(), &event(Level::INFO, "a", "m", &fields), &unscrubbed);
    let value = read(&line);
    assert_eq!(value["field_level"], "1", "{line}");
    assert_eq!(value["field_time"], "2");
    assert_eq!(value["field_message"], "3");
    assert_eq!(value["field_module"], "4");
    assert_eq!(value["n"], "6");
    assert_eq!(value["level"], "info");
    assert_eq!(value["module"], "a");
    assert_eq!(value["message"], "[a] m");
}

#[test]
fn quotes_backslashes_and_line_breaks_stay_inside_their_strings() {
    let fields = vec![("k\"ey", "v\\al\n\"ue".to_owned())];
    let line = json(TimeStyle::Default, stamp(), &event(Level::ERROR, "a\"b", "m\r\n\"x\"", &fields), &unscrubbed);
    assert!(!line.contains(['\n', '\r']));
    let value = read(&line);
    assert_eq!(value["k\"ey"], "v\\al \"ue");
    assert_eq!(value["message"], "[a\"b] m  \"x\"");
}

#[test]
fn the_jsonl_line_is_mediamtxs_structured_line() {
    // MediaMTX 1.21.3: {"timestamp":"2026-12-14T17:36:28.429+01:00","level":"INF","message":"[RTSP] listener opened on :8554 (TCP)"}
    let line = jsonl(TimeStyle::UnixMs, stamp(), &event(Level::INFO, "rtsp", "listener opened", &[]), &unscrubbed);
    assert_eq!(
        line,
        r#"{"timestamp":"2026-12-14T17:36:28.429+01:00","level":"INF","message":"[RTSP] listener opened"}"#
    );
    let value = read(&line);
    assert_eq!(value.keys().map(String::as_str).collect::<Vec<_>>(), ["level", "message", "timestamp"]);
}

#[test]
fn the_jsonl_words_are_mediamtxs_and_the_fields_follow_the_message() {
    let fields = vec![("addr", "1.2.3.4:5".to_owned()), ("who", "a b".to_owned())];
    let word = |level| jsonl(TimeStyle::Default, stamp(), &event(level, "a", "m", &[]), &unscrubbed);
    assert!(word(Level::DEBUG).contains(r#""level":"DEB""#));
    assert!(word(Level::WARN).contains(r#""level":"WAR""#));
    assert!(word(Level::ERROR).contains(r#""level":"ERR""#));
    let line = jsonl(TimeStyle::Default, stamp(), &event(Level::INFO, "a", "m", &fields), &unscrubbed);
    let value = read(&line);
    assert_eq!(value["message"], "[A] m addr=1.2.3.4:5 who=\"a b\"");
}

#[test]
fn a_scrubbed_secret_is_in_no_piece_of_any_format() {
    fn hide(text: &str) -> Cow<'_, str> {
        Cow::Owned(text.replace("hunter2", "***"))
    }
    let fields = vec![("url", "rtsp://hunter2@cam".to_owned()), ("hunter2", "x".to_owned())];
    for layout in [Format::Text, Format::Color, Format::Json, Format::Jsonl] {
        let e = event(Level::INFO, "mod-hunter2", "pw hunter2 here", &fields);
        let line = render(layout, TimeStyle::Default, stamp(), &e, &hide);
        assert!(!line.contains("hunter2"), "{layout:?}: {line}");
        assert!(line.contains("***"), "{layout:?}: {line}");
    }
}

#[test]
fn a_line_is_one_line_and_bounded_in_every_format() {
    let big = "x\n".repeat(10 * MAX_MESSAGE_BYTES);
    let fields: Vec<(&str, String)> = (0..40).map(|_| ("f", big.clone())).collect();
    for layout in [Format::Text, Format::Color, Format::Json, Format::Jsonl] {
        let line = render(layout, TimeStyle::Default, stamp(), &event(Level::INFO, &big, &big, &fields), &unscrubbed);
        assert!(!line.contains(['\n', '\r']), "{layout:?}");
        assert!(line.len() < 16 * 1024, "{layout:?}: {} bytes", line.len());
    }
}

#[test]
fn the_names_log_format_takes() {
    assert_eq!(Format::parse("text"), Some(Format::Text));
    assert_eq!(Format::parse("COLOR"), Some(Format::Color));
    assert_eq!(Format::parse("json"), Some(Format::Json));
    assert_eq!(Format::parse("jsonl"), Some(Format::Jsonl));
    assert_eq!(Format::parse("xml"), None);
    assert_eq!(Format::parse(""), None, "the empty value is the caller's to resolve");
}

/// The kinds and the order of a line's keys: `level:s`, `time:n`...
fn shape(line: &str) -> Vec<String> {
    parse_object(line)
        .unwrap_or_else(|e| panic!("{e}: {line}"))
        .iter()
        .map(|(k, v)| format!("{k}:{}", if matches!(v, Json::Num(_)) { 'n' } else { 's' }))
        .collect()
}

/// Lines go2rtc 1.9.15 wrote (`fixtures/`, `log.format: json`, a real run):
/// oxrtc's line for the same event has the same keys, in the same order, of
/// the same kinds, once its one added key is set aside.
#[test]
fn the_json_line_has_the_shape_of_the_real_go2rtcs() {
    let reference = include_str!("../fixtures/go2rtc-1.9.15-json.jsonl");
    let listen = reference.lines().find(|l| l.contains("[rtsp] listen")).unwrap();
    let fields = vec![("addr", "127.0.0.1:0".to_owned())];
    let ours = json(TimeStyle::Default, stamp(), &event(Level::INFO, "rtsp", "listen", &fields), &unscrubbed);
    let mut ours = shape(&ours);
    assert_eq!(ours.remove(3), "module:s");
    assert_eq!(ours, shape(listen));
    // An event with several fields, and the debug level's word.
    let build = reference.lines().find(|l| l.contains("\"message\":\"build\"")).unwrap();
    let fields = vec![("version", "go1.27.3".to_owned()), ("vcs.time", "2026-10-25T12:22:07Z".to_owned())];
    let ours = json(TimeStyle::Default, stamp(), &event(Level::DEBUG, "app", "build", &fields), &unscrubbed);
    let mut ours = shape(&ours);
    ours.remove(ours.iter().position(|k| k == "module:s").unwrap());
    assert_eq!(ours, shape(build));
    assert!(build.starts_with("{\"level\":\"debug\""));
}

/// Lines MediaMTX 1.21.3 wrote with `logStructured: yes`: the same keys in
/// the same order, a timestamp that reads as RFC 3339 with an offset and the
/// same level words.
#[test]
fn the_jsonl_line_has_the_shape_of_the_real_mediamtxs() {
    let reference = include_str!("../fixtures/mediamtx-1.21.3-structured.jsonl");
    for line in reference.lines() {
        let ours = jsonl(TimeStyle::Default, stamp(), &event(Level::INFO, "path cam", "created", &[]), &unscrubbed);
        assert_eq!(shape(&ours), shape(line), "{line}");
        let pairs = parse_object(line).unwrap();
        let Json::Str(timestamp) = &pairs[0].1 else { panic!("{line}") };
        assert!(timestamp.ends_with("+01:00") && timestamp.contains('T'), "{timestamp}");
        let Json::Str(level) = &pairs[1].1 else { panic!("{line}") };
        assert!(["DEB", "INF", "WAR", "ERR"].contains(&level.as_str()), "{level}");
    }
}

#[test]
fn a_painted_line_without_its_colours_is_the_text_line() {
    let fields = listen();
    for level in [Level::ERROR, Level::WARN, Level::INFO, Level::DEBUG, Level::TRACE] {
        // A message that carries its own escape is blanked by the painter, so
        // only the painter's sequences are taken out.
        let e = event(level, "rtsp", "listen \u{1b}[31m[m=1", &fields);
        let painted = color(TimeStyle::Default, stamp(), &e, &unscrubbed);
        assert!(painted.contains('\u{1b}'), "{painted:?}");
        assert_eq!(unpainted(painted.as_bytes()), text(TimeStyle::Default, stamp(), &e, &unscrubbed).into_bytes());
    }
}
