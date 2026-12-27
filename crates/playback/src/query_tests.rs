#![allow(clippy::unwrap_used)]

use super::*;

fn params(query: &str) -> Params {
    Params::parse(query).unwrap()
}

#[test]
fn names_are_held_to_mediamtxs_rule_with_its_words() {
    for (query, said) in [
        ("", "invalid path name: cannot be empty ()"),
        ("path=", "invalid path name: cannot be empty ()"),
        ("path=cam;x=1", "invalid path name: cannot be empty ()"),
        ("path=/a", "invalid path name: can't begin with a slash (/a)"),
        ("path=a/", "invalid path name: can't end with a slash (a/)"),
        (
            "path=a%20b",
            "invalid path name: can contain only alphanumeric characters, underscore, dot, minus, slash (a b)",
        ),
        ("path=..", "invalid path name: can't contain dot path segments (..)"),
        ("path=a/../b", "invalid path name: can't contain dot path segments (a/../b)"),
        ("path=a%2f.", "invalid path name: can't contain dot path segments (a/.)"),
    ] {
        assert_eq!(params(query).name(), Err(said.to_owned()), "{query}");
    }
    assert_eq!(params("path=cam&path=nope").name(), Ok("cam".to_owned()), "the first of two");
    assert_eq!(params("path=a&src=b").name(), Ok("b".to_owned()), "src is oxrtc's own");
    assert_eq!(params("src=&path=a").name(), Ok("a".to_owned()));
    assert_eq!(params("path=a/b").name(), Ok("a/b".to_owned()), "MediaMTX takes a slash");
}

#[test]
fn only_a_stream_name_reaches_a_catalog() {
    for name in ["cam", "a.b-c_9", "..a", "CON", "a/b", "a b", "\u{fc}", &"n".repeat(256)] {
        assert!(recordable(name), "{name}");
    }
    for name in ["", ".", "..", "a/../b", "/a", "a/", "a\\b", "a?b", "a#b", "a\u{0}b", &"n".repeat(257)] {
        assert!(!recordable(name), "{name:?}");
    }
    assert_eq!(not_configured("a/b"), "path 'a/b' is not configured");
}

#[test]
fn a_list_reads_its_times_and_its_page() {
    let range = params("path=cam&start=&end=2026-12-01T10:00:00%2B01:00").range().unwrap();
    assert_eq!(range.start, None);
    assert_eq!(range.end.unwrap().to_string(), "2026-12-01T10:00:00+01:00");
    let said = params("start=bad&end=worse").range().unwrap_err();
    assert!(said.starts_with("invalid start: parsing time \"bad\""), "{said}");
    let said = params("end=worse").range().unwrap_err();
    assert!(said.starts_with("invalid end: parsing time \"worse\""), "{said}");

    assert_eq!(params("").page(), Ok(Page::default()));
    assert_eq!(params("offset=0&limit=5").page(), Ok(Page { offset: 0, limit: Some(5) }));
    for bad in ["limit=0", "limit=-1", "limit=+1", "limit=x", "offset=-1", "offset=99999999999999999999999"] {
        assert!(params(bad).page().unwrap_err().starts_with("invalid "), "{bad}");
    }
}

#[test]
fn a_get_reads_start_duration_and_format_in_that_order() {
    let at = "start=2026-12-01T10:00:00Z";
    let cut = params(&format!("{at}&duration=3.5")).get().unwrap();
    assert_eq!(cut.duration_ns, 3_500_000_000);
    assert_eq!(cut.format, Format::Fmp4);
    assert_eq!(cut.filename, None);
    let cut = params(&format!("{at}&duration=1m&format=mp4&filename=a%20b.mp4")).get().unwrap();
    assert_eq!((cut.duration_ns, cut.format, cut.filename.as_deref()), (60_000_000_000, Format::Mp4, Some("a b.mp4")));
    assert_eq!(params(&format!("{at}&duration=1&format=fmp4")).get().unwrap().format, Format::Fmp4);

    for (query, said) in [
        ("duration=x&format=ts".to_owned(), "invalid start: parsing time \"\" as "),
        (format!("{at}&format=ts"), "invalid duration: time: invalid duration \"\""),
        (format!("{at}&duration=5x"), "invalid duration: time: unknown unit \"x\" in duration \"5x\""),
        // MediaMTX answers the same for `ts`.
        (format!("{at}&duration=1&format=ts"), "invalid format: ts"),
        (format!("{at}&duration=1&format=MP4"), "invalid format: MP4"),
    ] {
        let error = params(&query).get().unwrap_err();
        assert!(error.starts_with(said), "{query}: {error}");
    }
}

#[test]
fn what_is_quoted_back_is_bounded() {
    let long = "a".repeat(10_000);
    for error in [
        params(&format!("path={long}%20")).name().unwrap_err(),
        params(&format!("start={long}")).range().unwrap_err(),
        params(&format!("start=2026-12-01T10:00:00.{}Z", "0".repeat(10_000))).range().unwrap_err(),
        params(&format!("start=2026-12-01T10:00:00Z&duration={}", "0".repeat(10_000))).get().unwrap_err(),
        params(&format!("start=2026-12-01T10:00:00Z&duration=1&format={long}")).get().unwrap_err(),
    ] {
        assert!(error.len() < 4 * MAX_ECHO, "{}", error.len());
    }
    let cut = params(&format!("start=2026-12-01T10:00:00Z&duration=1&filename={long}")).get().unwrap();
    assert_eq!(cut.filename.map(|f| f.len()), Some(MAX_ECHO));
    assert_eq!(Params::parse(&"a&".repeat(MAX_PAIRS + 1)).unwrap_err(), "too many query parameters");
}
