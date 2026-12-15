//! The key registry (`oxrtc_api::config::keys`) held to the parser both ways
//! (F22KY1): every key the parser accepts is a row and no row names a key the
//! parser refuses; every row's valid samples parse without a warning and
//! every refused sample is refused with an error that names the key and never
//! the value. A key a lane adds to the parser without its row fails here with
//! the row to write.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod probe;

use std::collections::BTreeSet;

use oxrtc_api::config::keys::{self, Kind, NOT_READ, NotReadScope};
use oxrtc_api::config::{VENDOR_SECTIONS, parse};

#[test]
fn every_key_the_parser_accepts_is_a_row_and_no_other() {
    let (accepted, sections) = probe::accepted();
    let rows: BTreeSet<String> = keys::all().filter(|k| !k.is_any_name()).map(|k| k.path.to_owned()).collect();
    let missing: Vec<&String> = accepted.difference(&rows).collect();
    let gone: Vec<&String> = rows.difference(&accepted).collect();
    assert!(
        missing.is_empty(),
        "accepted by the parser, no row in crates/api/src/config/keys/: {missing:?} (one `Key` per path, in its section's file)"
    );
    assert!(gone.is_empty(), "a row of the registry the parser does not accept: {gone:?}");
    let named: BTreeSet<&str> = keys::all().filter(|k| k.is_named()).map(|k| k.path).collect();
    for expected in ["streams.<name>", "publish.<name>", "ffmpeg.<name>", "log.<module>", "env.<NAME>", "paths.<name>"]
    {
        assert!(named.contains(expected), "{expected} has no row");
    }
    let sections_of_rows: BTreeSet<&str> = keys::all().map(|k| k.section()).collect();
    for section in &sections {
        assert!(sections_of_rows.contains(section.as_str()), "the section {section}: has no row");
    }
    assert_eq!(sections_of_rows.len(), sections.len(), "{sections_of_rows:?} against {sections:?}");
}

#[test]
fn every_valid_sample_parses_without_a_warning() {
    let mut tried = 0;
    for key in keys::all().filter(|k| !matches!(k.kind, Kind::Section)) {
        for value in key.kind.valid() {
            // go2rtc's switch that oxrtc warns about and does not follow.
            if key.path == "api.local_auth" && value == oxrtc_api::config::Tree::Bool(false) {
                continue;
            }
            // `udp` in the list needs `rtsp.udp_listen`, which the same file would
            // then have to name beside it: that pair is held in config/transports.rs.
            if key.path == "rtsp.transports" && format!("{value:?}").contains("udp") {
                continue;
            }
            let text = key.document_text(value);
            let (_, said) = parse(&text).unwrap_or_else(|e| panic!("{}: {e}\n{text}", key.path));
            assert!(said.is_empty(), "{}: {said:?}\n{text}", key.path);
            tried += 1;
        }
    }
    assert!(tried > 250, "{tried}");
}

/// Rows whose refused samples the parser takes, each with the reason: the
/// registry's `Kind` still says what the schema should hold them to.
const NOT_REFUSED_AT_PARSE: [(&str, &str); 5] = [
    ("publish.max_per_stream", "a text or a list under this key is a stream named so (publish.rs)"),
    ("publish.max_total", "a text or a list under this key is a stream named so (publish.rs)"),
    ("log.level", "the level is checked when the logger applies it, with the module names (log_section.rs)"),
    ("log.<module>", "the level is checked when the logger applies it, with the module names (log_section.rs)"),
    ("env.<NAME>", "only the shape of `env:` is held when the file is parsed; the values are read as raw text"),
];

#[test]
fn every_refused_sample_is_refused_naming_the_key_and_not_the_value() {
    let mut tried = 0;
    let mut lenient = Vec::new();
    for key in keys::all().filter(|k| !matches!(k.kind, Kind::Section)) {
        if NOT_REFUSED_AT_PARSE.iter().any(|(path, _)| *path == key.path) {
            continue;
        }
        for value in key.kind.refused() {
            let text = key.document_text(value);
            match parse(&text) {
                Err(e) => {
                    let said = e.to_string();
                    let needle = if key.is_any_name() { key.path.split('<').next().unwrap_or("") } else { key.leaf() };
                    assert!(said.contains(needle), "{}: {said}\n{text}", key.path);
                    assert!(!said.contains("zq9x"), "{}: the error repeats the value: {said}", key.path);
                    tried += 1;
                }
                Ok(_) => lenient.push(format!("{}: {}", key.path, text.replace('\n', " / "))),
            }
        }
    }
    assert!(lenient.is_empty(), "the parser accepts what the registry says it refuses:\n{}", lenient.join("\n"));
    assert!(tried > 200, "{tried}");
}

#[test]
fn a_go2rtc_key_oxrtc_does_not_serve_is_a_warning_and_not_a_row() {
    let rows: BTreeSet<&str> = keys::all().map(|k| k.path).collect();
    for row in NOT_READ {
        assert!(!rows.contains(row.path), "{} is a row and not read at once", row.path);
        assert!(!row.hint.is_empty() && !row.hint.to_lowercase().contains("unknown"), "{}", row.path);
        let text = match row.scope {
            NotReadScope::Section => format!("{}:\n", row.path),
            NotReadScope::Key => {
                let (section, key) = row.path.split_once('.').unwrap();
                format!("{section}:\n  {key}:\n")
            }
        };
        let (_, said) = parse(&text).unwrap_or_else(|e| panic!("{}: {e}", row.path));
        assert!(!said.is_empty(), "{} is served now: take it out of NOT_READ and give it its row", row.path);
    }
}

#[test]
fn the_vendor_sections_are_accepted_silently_and_have_no_rows() {
    for section in VENDOR_SECTIONS {
        let (_, said) = parse(&format!("{section}:\n  anything: 1\n")).unwrap();
        assert!(said.is_empty(), "{section}: {said:?}");
        assert!(keys::all().all(|k| k.section() != section), "{section} has rows");
        assert!(NOT_READ.iter().all(|n| n.path != section), "{section} is not read and accepted at once");
    }
}
