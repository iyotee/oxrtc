use proptest::prelude::*;

use super::*;
use crate::{Container, Platform};

const DEFAULT: &str = "/rec/%path/%Y-%m-%d_%H-%M-%S-%f_%z";

fn template(text: &str, platform: Platform) -> PathTemplate {
    PathTemplate::parse_for(text, Container::Fmp4, platform).unwrap()
}

fn at(seconds: u64, micros: u32) -> SystemTime {
    UNIX_EPOCH + Duration::new(seconds, micros * 1000)
}

fn east(seconds: i32) -> TimeZone {
    TimeZone::fixed(Offset::from_seconds(seconds).unwrap())
}

/// The path below the root, with `/` between its parts.
fn below(template: &PathTemplate, path: &Path) -> String {
    let parts: Vec<_> = path.strip_prefix(template.root()).unwrap().iter().map(|p| p.to_str().unwrap()).collect();
    parts.join("/")
}

/// 2026-12-01 11:23:52.298065 UTC.
const START: (u64, u32) = (1_796_124_232, 298_065);

#[test]
fn encoded_and_read_back_as_mediamtx_names_them() {
    let start = at(START.0, START.1);
    for (format, offset, want) in [
        (DEFAULT, 3600, "cam/2026-12-01_12-23-52-298065_+0100.mp4"),
        (DEFAULT, 0, "cam/2026-12-01_11-23-52-298065_Z.mp4"),
        (DEFAULT, 19_800, "cam/2026-12-01_16-53-52-298065_+0530.mp4"),
        (DEFAULT, -12_600, "cam/2026-12-01_07-53-52-298065_-0330.mp4"),
        ("/rec/%path/%s.%f", 3600, "cam/1796124232.298065.mp4"),
        ("/rec/%path_%s-%f", 0, "cam_1796124232-298065.mp4"),
        ("/rec/%Y/%m/%d/%path/%H%M%S.%f%z", 3600, "2026/12/01/cam/122352.298065+0100.mp4"),
    ] {
        let template = template(format, Platform::Unix);
        let path = template.encode("cam", start, &east(offset)).unwrap();
        assert_eq!(below(&template, &path), want);
        let back = template.decode(&path, &east(offset)).unwrap();
        assert_eq!(back, SegmentName { stream: "cam".to_owned(), start, offset_s: offset }, "{want}");
    }
}

#[test]
fn a_name_that_ends_like_a_variable_is_still_the_name() {
    for (format, name) in [
        ("/rec/%path%z_%Y%m%d%H%M%S%f", "camZ"),
        ("/rec/%path_%s", "cam_1_2"),
        ("/rec/%path%s", "cam1796124232"),
        ("/rec/%path.%s.mp4", "a.mp4.b"),
        ("/rec/%s%path", "1111111111"),
    ] {
        let template = template(format, Platform::Unix);
        for zone in [east(0), east(-3600)] {
            let path = template.encode(name, at(START.0, 0), &zone).unwrap();
            assert_eq!(template.decode(&path, &zone).unwrap().stream, name, "{format}");
        }
    }
}

#[test]
fn what_is_not_a_segment_of_the_template_is_not_read() {
    let template = template(DEFAULT, Platform::Unix);
    let zone = east(0);
    let good = "cam/2026-12-01_11-23-52-298065_Z.mp4";
    assert!(template.decode(&template.root().join(good), &zone).is_some());
    for other in [
        "cam/2026-12-01_11-23-52-298065_Z.mp4.part",
        "cam/2026-12-01_11-23-52-298065_Z.ts",
        "cam/2026-12-01_11-23-52_Z.mp4",
        "cam/2026-13-01_11-23-52-298065_Z.mp4",
        "cam/2026-02-30_11-23-52-298065_Z.mp4",
        "cam/2026-12-01_24-23-52-298065_Z.mp4",
        "cam/2026-12-01_11-23-52-298065_+0160.mp4",
        "cam/2026-12-01_11-23-52-298065_0100.mp4",
        "cam/2026-12-01_11-23-52-298065_Z.mp4/x",
        "cam/x/2026-12-01_11-23-52-298065_Z.mp4",
        "2026-12-01_11-23-52-298065_Z.mp4",
        "ca m/2026-12-01_11-23-52-298065_Z.mp4",
        "~cam/2026-12-01_11-23-52-298065_Z.mp4",
        "cam/+026-12-01_11-23-52-298065_Z.mp4",
        "cam/1969-12-31_23-59-59-000000_Z.mp4",
        "cam/0000-01-01_00-00-00-000000_Z.mp4",
    ] {
        assert_eq!(template.decode(&template.root().join(other), &zone), None, "{other}");
    }
    assert_eq!(template.decode(Path::new("/elsewhere/cam/2026-12-01_11-23-52-298065_Z.mp4"), &zone), None);
}

#[test]
fn a_variable_written_twice_says_the_same() {
    let template = template("/rec/%path/%Y/%Y-%m-%d_%H-%M-%S_%path", Platform::Unix);
    let zone = east(0);
    assert!(template.decode(&template.root().join("a/2026/2026-12-01_11-23-52_a.mp4"), &zone).is_some());
    for other in ["a/2025/2026-12-01_11-23-52_a.mp4", "a/2026/2026-12-01_11-23-52_b.mp4"] {
        assert_eq!(template.decode(&template.root().join(other), &zone), None, "{other}");
    }
}

/// A name the system would read as something else is written escaped, and only
/// then: each result is under the root and is read back as the stream.
#[test]
fn names_the_system_misreads_are_escaped_only_where_it_would() {
    let zone = east(0);
    let start = at(START.0, 0);
    for (platform, format, name, want) in [
        (Platform::Unix, "/rec/%path/%s", ".", "~~/1796124232.mp4"),
        (Platform::Unix, "/rec/%path/%s", "..", "~~~/1796124232.mp4"),
        (Platform::Unix, "/rec/%path/%s", "CON", "CON/1796124232.mp4"),
        (Platform::Unix, "/rec/%path/%s", "cam.", "cam./1796124232.mp4"),
        (Platform::Windows, "/rec/%path/%s", "..", "~~~/1796124232.mp4"),
        (Platform::Windows, "/rec/%path/%s", "cam.", "~cam~/1796124232.mp4"),
        (Platform::Windows, "/rec/%path/%s", "CON", "~CON/1796124232.mp4"),
        (Platform::Windows, "/rec/%path/%s", "nul.1", "~nul.1/1796124232.mp4"),
        (Platform::Windows, "/rec/%path.%s", "aux", "~aux.1796124232.mp4"),
        (Platform::Windows, "/rec/%path_%s", "aux", "aux_1796124232.mp4"),
        (Platform::Windows, "/rec/%path_%s", "cam.", "cam._1796124232.mp4"),
    ] {
        let template = template(format, platform);
        let path = template.encode(name, start, &zone).unwrap();
        assert_eq!(below(&template, &path), want, "{platform:?} {name}");
        assert_eq!(template.decode(&path, &zone).unwrap().stream, name, "{want}");
    }
}

#[test]
fn a_part_no_escape_can_save_is_refused() {
    let zone = east(0);
    let start = at(START.0, 0);
    // The template itself makes the device, or the trailing dot.
    for (format, name) in [("/rec/%path/CON/%s", "cam"), ("/rec/%pathN.%s", "CO"), ("/rec/%path./%s", "cam")] {
        let template = template(format, Platform::Windows);
        assert_eq!(template.encode(name, start, &zone), Err(TemplateError::Component), "{format}");
    }
}

#[test]
fn a_name_that_is_no_stream_never_reaches_a_path() {
    let template = template(DEFAULT, Platform::Unix);
    for name in ["", "a/b", "a\\b", "a b", "~x", &"a".repeat(129)] {
        assert_eq!(template.encode(name, at(START.0, 0), &east(0)), Err(TemplateError::Name), "{name:?}");
        assert_eq!(template.stream_dirs(name), Err(TemplateError::Name), "{name:?}");
    }
}

#[test]
fn a_part_over_255_bytes_is_refused() {
    let text = format!("/rec/%path{}/%s", "x".repeat(200));
    let template = template(&text, Platform::Unix);
    assert!(template.encode(&"a".repeat(55), at(START.0, 0), &east(0)).is_ok());
    assert_eq!(template.encode(&"a".repeat(56), at(START.0, 0), &east(0)), Err(TemplateError::Component));
}

#[test]
fn a_clock_never_set_still_names_a_segment_that_is_read_back() {
    // A board with no battery starts at 1970; ten digits are written all the
    // same.
    let template = template("/rec/%path/%s", Platform::Unix);
    let path = template.encode("cam", at(42, 0), &east(0)).unwrap();
    assert_eq!(below(&template, &path), "cam/0000000042.mp4");
    assert_eq!(template.decode(&path, &east(0)).unwrap().start, at(42, 0));
    let before = UNIX_EPOCH - Duration::from_secs(1);
    assert_eq!(template.encode("cam", before, &east(0)), Err(TemplateError::Clock));
}

/// Central European time: clocks go back from 03:00 to 02:00 on 25 October
/// 2026, so 02:30 happens twice and only `%z` tells which.
#[test]
fn the_hour_a_clock_is_set_back_is_told_apart_by_the_zone() {
    let zone = TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
    let (first, second) = (at(1_792_888_200, 0), at(1_792_891_800, 0));
    let with = template(DEFAULT, Platform::Unix);
    let a = with.encode("cam", first, &zone).unwrap();
    let b = with.encode("cam", second, &zone).unwrap();
    assert_eq!(below(&with, &a), "cam/2026-10-25_02-30-00-000000_+0200.mp4");
    assert_eq!(below(&with, &b), "cam/2026-10-25_02-30-00-000000_+0100.mp4");
    assert_eq!(with.decode(&a, &zone).unwrap().start, first);
    assert_eq!(with.decode(&b, &zone).unwrap().start, second);
    // Without it the two have one name, read as the first.
    let without = template("/rec/%path/%Y-%m-%d_%H-%M-%S", Platform::Unix);
    let path = without.encode("cam", second, &zone).unwrap();
    assert_eq!(without.encode("cam", first, &zone).unwrap(), path);
    assert_eq!(without.decode(&path, &zone).unwrap().start, first);
}

#[test]
fn the_directories_of_a_stream() {
    for (format, name, want) in [
        (DEFAULT, "cam", vec!["cam"]),
        ("/rec/by-name/%path/all/%Y/%m%d%H%M%S", "cam", vec!["cam", "all"]),
        ("/rec/%Y/%path/%m%d%H%M%S", "cam", vec![]),
        ("/rec/%path_%s", "cam", vec![]),
    ] {
        let template = template(format, Platform::Unix);
        assert_eq!(template.stream_dirs(name).unwrap(), want, "{format}");
    }
    assert_eq!(template(DEFAULT, Platform::Windows).stream_dirs("..").unwrap(), ["~~~"]);
}

/// Any name, any time to the year 9999 and any offset to 14 hours: what is
/// encoded is under the root and is read back as it was, on every platform.
fn round_trips(format: &str, platform: Platform, name: &str, seconds: u64, micros: u32, offset: i32) {
    let template = template(format, platform);
    let zone = east(offset);
    let start = at(seconds, micros);
    let path = template.encode(name, start, &zone).unwrap();
    assert!(path.starts_with(template.root()), "{path:?}");
    for part in path.strip_prefix(template.root()).unwrap().iter() {
        assert!(!platform.misreads(part.to_str().unwrap()), "{path:?}");
    }
    let start = if format.contains("%f") { start } else { at(seconds, 0) };
    let want = SegmentName { stream: name.to_owned(), start, offset_s: offset };
    assert_eq!(template.decode(&path, &zone), Some(want), "{path:?}");
}

proptest! {
    #[test]
    fn any_name_time_and_zone_round_trips(
        name in prop_oneof!["[A-Za-z0-9_.-]{1,128}", "(CON|nul|COM1|lpt0)(\\.[a-z]{0,4})?", "\\.{1,4}", "[a-z]{1,8}\\.{1,3}"],
        seconds in 0u64..=9_999_999_999,
        micros in 0u32..1_000_000,
        minutes in -14i32 * 60..=14 * 60,
        format in prop_oneof![
            Just(DEFAULT),
            Just("/rec/%path/%s.%f"),
            Just("/rec/%path_%s_%f"),
            Just("/rec/%path/%Y/%m/%d/%H-%M-%S-%f%z"),
            Just("/rec/%path/%Y-%m-%d_%H-%M-%S_%z"),
        ],
    ) {
        for platform in [Platform::Windows, Platform::MacOs, Platform::Unix] {
            round_trips(format, platform, &name, seconds, micros, minutes * 60);
        }
    }
}
