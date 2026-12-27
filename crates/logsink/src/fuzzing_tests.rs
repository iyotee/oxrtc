#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// `log_line_random`: any bytes make an event, and every layout of it holds.
    #[test]
    fn log_line_random(data in proptest::collection::vec(any::<u8>(), 0..4096)) {
        prop_assert_eq!(log_line(&data), Ok(()));
    }

    /// `log_line_as_written`: the events a program writes (module names,
    /// messages with secrets in URLs, a few fields) rather than random bytes.
    #[test]
    fn log_line_as_written(
        module in "[a-z0-9_]{0,12}",
        message in ".{0,300}",
        names in proptest::collection::vec("[a-z_]{0,8}", 0..10),
        values in proptest::collection::vec(".{0,80}", 0..10),
    ) {
        let fields: Vec<(&str, String)> = names.iter().map(String::as_str).zip(values.iter().cloned()).collect();
        let event = Event { level: Level::INFO, module: &module, message: &message, fields: &fields };
        let stamp = Stamp { unix_nanos: 1_797_266_188_429_000_000, offset_seconds: 3600 };
        for layout in [Format::Text, Format::Color, Format::Json, Format::Jsonl] {
            let line = render(layout, TimeStyle::Default, stamp, &event, &crate::format::unscrubbed);
            prop_assert_eq!(check(layout, TimeStyle::Default, &line, "s3cr3t-Value-7"), Ok(()));
        }
    }
}

#[test]
fn the_reader_refuses_what_the_writer_must_never_write() {
    assert!(parse_object("{\"a\":\"x\ny\"}").is_err(), "a raw line feed in a string");
    assert!(parse_object("{\"a\":\"x\\qy\"}").is_err(), "an escape the writer does not make");
    assert!(parse_object("{\"a\":\"x\"").is_err(), "no closing brace");
    assert!(parse_object("{\"a\":01}").is_err(), "a leading zero");
    assert!(parse_object("{\"a\":\"x\"} tail").is_err());
    assert_eq!(parse_object("{\"a\":-5,\"b\":\"q\\\"\"}").unwrap().len(), 2);
}

#[test]
fn the_seeds_of_the_corpus_pass() {
    assert_eq!(log_line(&[]), Ok(()));
    assert_eq!(log_line(&[0xff; 600]), Ok(()));
    assert_eq!(log_line(b"\x02\x02\x02\x01\x0b\x00\x00\x00"), Ok(()));
}

#[test]
fn a_line_that_breaks_a_rule_is_named() {
    assert!(
        check(
            Format::Json,
            TimeStyle::Default,
            "{\"level\":\"x\",\"level\":\"y\",\"module\":\"m\",\"message\":\"\"}",
            "z"
        )
        .is_err()
    );
    assert!(check(Format::Text, TimeStyle::Default, "a\u{2028}b", "z").is_err());
    assert!(check(Format::Text, TimeStyle::Default, "has z inside", "z").is_err());
    assert!(check(Format::Jsonl, TimeStyle::Default, "{\"timestamp\":\"t\",\"level\":\"INF\"}", "z").is_err());
}
