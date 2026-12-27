use proptest::prelude::*;

use super::*;

#[test]
fn the_name_rule_is_the_cores_plain_rule() {
    let long = "a".repeat(128);
    let longer = "a".repeat(129);
    let mut names: Vec<String> =
        ["", ".", "..", "cam", "Cam_1.sub-2", "a b", "a/b", "a\\b", "é", "~a", "a%", &long, &longer]
            .iter()
            .map(|n| (*n).to_owned())
            .collect();
    names.extend((0u8..=127).map(|b| format!("a{}", char::from(b))));
    for name in names {
        assert_eq!(is_stream_name(&name), oxrtc_core::paths::is_plain_name(&name), "{name:?}");
    }
    assert_eq!(MAX_NAME_LEN, long.len());
}

#[test]
fn windows_device_names_in_any_case_with_or_without_an_extension() {
    for device in ["CON", "con", "PRN", "Aux", "nul", "COM0", "com1", "COM9", "LPT0", "lpt9", "CON.mp4", "nul.a.b"] {
        assert!(is_device_name(device), "{device}");
    }
    for name in ["CONS", "co", "COM", "COM10", "LPTA", "xCON", "CON-1", "_nul", "COM1x", "", "1"] {
        assert!(!is_device_name(name), "{name}");
    }
}

/// The matrix: what each platform reads as something else.
#[test]
fn what_each_platform_misreads() {
    for (component, windows, unix) in [
        ("cam", false, false),
        ("", true, true),
        (".", true, true),
        ("..", true, true),
        ("...", true, false),
        ("cam.", true, false),
        ("cam ", true, false),
        ("CON", true, false),
        ("nul.mp4", true, false),
        (".hidden", false, false),
        ("a..b", false, false),
    ] {
        assert_eq!(Platform::Windows.misreads(component), windows, "Windows {component:?}");
        assert_eq!(Platform::Unix.misreads(component), unix, "Unix {component:?}");
        assert_eq!(Platform::MacOs.misreads(component), unix, "macOS {component:?}");
    }
}

#[test]
fn what_each_platform_takes_in_a_name() {
    for c in ['\\', ':', '<', '>', '"', '|', '?', '*'] {
        assert!(!Platform::Windows.takes(c), "{c}");
        assert!(Platform::Unix.takes(c), "{c}");
    }
    for c in ['/', '\0', '\n'] {
        assert!(!Platform::Windows.takes(c) && !Platform::Unix.takes(c), "{c:?}");
    }
    assert!(Platform::Windows.takes('a') && Platform::Windows.takes(' ') && Platform::Windows.takes('é'));
}

#[test]
fn escaped_forms_are_read_back_and_no_other_is() {
    for (name, written) in [
        (".", "~~"),
        ("..", "~~~"),
        ("cam.", "~cam~"),
        ("cam..", "~cam~~"),
        ("CON", "~CON"),
        ("nul.x", "~nul.x"),
        ("com1.", "~com1~"),
    ] {
        assert_eq!(escape(name), written, "{name}");
        assert_eq!(unescape(written).as_deref(), Some(name), "{written}");
        assert!(!Platform::Windows.misreads(written) && !Platform::Unix.misreads(written), "{written}");
    }
    // A name that never needs the escaped form has none: `~cam` would be a
    // second directory of the stream `cam`.
    for written in ["~cam", "~", "~a~b", "~~cam", "a~", "~a b", ""] {
        assert_eq!(unescape(written), None, "{written:?}");
    }
    assert_eq!(unescape("cam").as_deref(), Some("cam"));
}

#[test]
fn names_that_differ_only_in_case_clash_where_the_file_system_folds_it() {
    let names = ["front", "Cam", "back", "cam"];
    assert_eq!(case_clash(names, Platform::Windows), Some(("Cam", "cam")));
    assert_eq!(case_clash(names, Platform::MacOs), Some(("Cam", "cam")));
    assert_eq!(case_clash(names, Platform::Unix), None, "two directories on Linux");
    assert_eq!(case_clash(["cam", "cam", "cam2"], Platform::Windows), None, "one stream said twice");
}

proptest! {
    #[test]
    fn every_name_has_a_form_no_platform_misreads(name in "[A-Za-z0-9_.-]{1,128}") {
        let written = escape(&name);
        for platform in [Platform::Windows, Platform::MacOs, Platform::Unix] {
            if platform.misreads(&name) {
                prop_assert!(!platform.misreads(&written), "{}", written);
                prop_assert_eq!(unescape(&written), Some(name.clone()));
            }
            // Beside text of a template too, where only the start can still
            // be a device name.
            let beside = format!("{written}_1.mp4");
            prop_assert!(!platform.misreads(&beside), "{}", beside);
        }
        prop_assert_eq!(unescape(&name), Some(name.clone()));
    }
}
