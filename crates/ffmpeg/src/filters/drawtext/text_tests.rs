use proptest::prelude::*;

use super::*;

fn ok(text: &str) -> String {
    canonical(text).unwrap()
}

#[test]
fn plain_text_and_the_default_timestamp() {
    assert_eq!(ok("Camera 1"), "Camera 1");
    assert_eq!(ok("caf\u{e9} \u{4e2d}"), "caf\u{e9} \u{4e2d}");
    assert_eq!(ok(DEFAULT), DEFAULT);
    assert_eq!(ok("%{localtime}"), "%{localtime}");
    assert_eq!(ok("%{gmtime:%H:%M}"), r"%{gmtime:%H\:%M}");
}

#[test]
fn the_allowed_expansions() {
    assert_eq!(ok("%{n} / %{frame_num}"), "%{n} / %{frame_num}");
    assert_eq!(ok("%{pts}"), "%{pts}");
    assert_eq!(ok("%{pts:hms}"), "%{pts:hms}");
    assert_eq!(ok("%{pts:flt}"), "%{pts:flt}");
    // An escaped colon and a bare one in a format are the same colon.
    assert_eq!(ok(r"%{localtime:%H\:%M\:%S}"), r"%{localtime:%H\:%M\:%S}");
    assert_eq!(ok("%{localtime:%H:%M:%S}"), r"%{localtime:%H\:%M\:%S}");
    assert_eq!(ok("%{localtime:%%}"), "%{localtime:%%}");
}

#[test]
fn a_literal_percent_and_backslash_are_escaped() {
    assert_eq!(ok("100%"), r"100\%");
    assert_eq!(ok("100% %x"), r"100\% \%x");
    assert_eq!(ok(r"a\\b"), r"a\\b");
    assert_eq!(ok(r"\%{n}"), r"\%{n}");
    assert_eq!(ok(r"\a"), "a");
    // A brace on its own is text.
    assert_eq!(ok("{a} }"), "{a} }");
}

#[test]
fn expansions_that_reach_further_are_refused() {
    for hostile in [
        "%{metadata:lavfi.signalstats.YAVG}",
        "%{eif:1+1:d}",
        "%{expr:1+1}",
        "%{e:1}",
        "%{expr_int_format:5:d}",
        "%{pict_type}",
        "%{rand:1}",
        "%{}",
        "%{LOCALTIME}",
        "%{ localtime}",
    ] {
        assert!(matches!(canonical(hostile), Err(TextError::Expansion(_))), "{hostile}: {:?}", canonical(hostile));
    }
    assert!(matches!(canonical("%{pts:gmtime}"), Err(TextError::Arguments("pts", _))));
    assert!(matches!(canonical("%{n:d}"), Err(TextError::Arguments(..))));
}

#[test]
fn formats_are_held_to_the_conversions_that_both_libraries_know() {
    for bad in [
        "%{localtime:%e}",
        "%{localtime:%u}",
        "%{localtime:%#d}",
        "%{localtime:%Q}",
        "%{localtime:%n}",
        "%{localtime:%Ec}",
        "%{localtime:%}",
        "%{localtime:%s}",
    ] {
        assert!(matches!(canonical(bad), Err(TextError::Conversion(_) | TextError::Unfinished)), "{bad}");
    }
    let long = format!("%{{localtime:{}}}", "a".repeat(65));
    assert_eq!(canonical(&long), Err(TextError::LongFormat));
}

#[test]
fn empty_long_and_control_text_is_refused() {
    assert_eq!(canonical(""), Err(TextError::Empty));
    assert_eq!(canonical(&"a".repeat(201)), Err(TextError::TooLong));
    assert!(canonical(&"a".repeat(200)).is_ok());
    for control in ["a\nb", "a\tb", "a\0b", "a\u{7f}", "\u{85}"] {
        assert_eq!(canonical(control), Err(TextError::Control), "{control:?}");
    }
    assert_eq!(canonical("%{localtime"), Err(TextError::Unfinished));
    assert_eq!(canonical("a\\"), Err(TextError::Unfinished));
}

#[test]
fn text_for_expansion_none_is_drawn_as_it_is() {
    assert_eq!(literal("100% %{n}").as_deref(), Ok("100% %{n}"));
    assert_eq!(literal(""), Err(TextError::Empty));
    assert_eq!(literal("a\nb"), Err(TextError::Control));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// An accepted text is written in a form that is accepted again, unchanged,
    /// and has no control character.
    #[test]
    fn what_is_accepted_is_canonical(text in "[ -~\u{e9}]{0,60}") {
        if let Ok(written) = canonical(&text) {
            prop_assert_eq!(canonical(&written), Ok(written.clone()));
            prop_assert!(!written.chars().any(char::is_control));
        }
    }

    /// Any text at all is accepted or refused, never a panic.
    #[test]
    fn any_text_is_accepted_or_refused(text in "\\PC{0,80}") {
        let _ = canonical(&text);
        let _ = literal(&text);
    }
}

/// The conversions that print nothing on Windows are written out with the ones
/// that work, so the picture is the same on every system.
#[test]
fn conversions_that_work_on_one_system_only_are_written_out() {
    assert_eq!(ok("%{localtime:%T}"), r"%{localtime:%H\:%M\:%S}");
    assert_eq!(ok("%{localtime:%F %R}"), r"%{localtime:%Y-%m-%d %H\:%M}");
    assert_eq!(ok("%{gmtime:%D|%h|%r}"), r"%{gmtime:%m/%d/%y|%b|%I\:%M\:%S %p}");
    // A doubled percent is not a conversion.
    assert_eq!(ok("%{localtime:%%T}"), "%{localtime:%%T}");
    for (conversion, _) in EXPANDED {
        assert!(!CONVERSIONS.contains(conversion), "{conversion} is both native and written out");
    }
}
