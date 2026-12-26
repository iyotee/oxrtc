use super::*;

const DEFAULT: &str = "./recordings/%path/%Y-%m-%d_%H-%M-%S-%f_%z";

fn parse(text: &str) -> Result<PathTemplate, TemplateError> {
    PathTemplate::parse_for(text, Container::Fmp4, Platform::Unix)
}

#[test]
fn mediamtx_default_is_read() {
    let template = PathTemplate::parse(DEFAULT, Container::Fmp4).unwrap();
    assert_eq!(template.root(), std::path::absolute("recordings").unwrap());
    assert_eq!(template.parts.len(), 2);
    assert_eq!(template.check_playback(), Ok(()));
    assert_eq!(template.warning(), None);
}

#[test]
fn the_rules_of_a_template() {
    for (text, want) in [
        ("", TemplateError::Length),
        ("rec/%s", TemplateError::NoStream),
        ("rec/plain", TemplateError::NoStream),
        ("rec/%path", TemplateError::NoTime),
        ("rec/%path/%Y-%m-%d_%H-%M", TemplateError::NoTime),
        ("rec/%path/%m-%d_%H-%M-%S", TemplateError::NoTime),
        ("rec/%path/%s/", TemplateError::NoFile),
        ("rec/%path/../%s", TemplateError::Dots),
        ("rec/%path/./%s", TemplateError::Dots),
        ("%path/%s/..", TemplateError::Dots),
        ("rec/%path-%path/%s", TemplateError::TwoNames),
        ("rec/%path/%s\n", TemplateError::Character),
        ("rec/%path/%s\0", TemplateError::Character),
    ] {
        assert_eq!(parse(text).unwrap_err(), want, "{text:?}");
    }
    // `.` and `..` before the first variable are the operator's directory.
    assert!(parse("../rec/./%path/%s").is_ok());
    // `%path` twice, in two parts; `%s` alone.
    assert!(parse("rec/%path/%path_%s").is_ok());
}

#[test]
fn bounds_are_met_and_passed() {
    let longest = format!("%path/%s{}", "a".repeat(MAX_TEMPLATE_BYTES - 8));
    assert!(parse(&longest).is_ok());
    assert_eq!(parse(&format!("{longest}a")).unwrap_err(), TemplateError::Length);
    let most = format!("%path/%s{}", "%f".repeat(MAX_VARIABLES - 2));
    assert!(parse(&most).is_ok());
    assert_eq!(parse(&format!("{most}%f")).unwrap_err(), TemplateError::Variables);
}

/// Found by the property tests: on Windows `//` starts a share's name, and
/// what was put under it as a root was not under it.
#[test]
fn every_template_taken_puts_its_segments_under_its_root() {
    for text in ["//%path/%s", "//server/%path/%s", "//server/share/%path/%s", "/%path/%s", "%path/%s"] {
        let Ok(template) = PathTemplate::parse(text, Container::Fmp4) else {
            continue;
        };
        let path = template.encode("cam", std::time::UNIX_EPOCH, &jiff::tz::TimeZone::UTC).unwrap();
        assert!(path.starts_with(template.root()), "{text}: {path:?} outside {:?}", template.root());
    }
    #[cfg(windows)]
    assert_eq!(PathTemplate::parse("//%path/%s", Container::Fmp4).unwrap_err(), TemplateError::Root);
}

#[test]
fn a_template_no_deeper_than_a_walk_looks() {
    let deepest = "%path/%Y/%m/%d/%H/%M/%S/%f";
    assert!(parse(deepest).is_ok());
    assert!(parse(&format!("a/b/c/{deepest}")).is_ok(), "before the first variable is the root");
    assert_eq!(parse(&format!("{deepest}/x")).unwrap_err(), TemplateError::Depth);
}

#[test]
fn what_windows_cannot_name_is_refused_there() {
    for c in [':', '?', '*', '"', '<', '>', '|'] {
        let text = format!("rec/%path/%s{c}x");
        assert_eq!(
            PathTemplate::parse_for(&text, Container::Fmp4, Platform::Windows).unwrap_err(),
            TemplateError::Character,
            "{text}"
        );
        assert_eq!(parse(&text).is_ok(), !cfg!(windows), "{text}");
    }
    // A drive letter is part of the root, where nothing is checked.
    assert!(PathTemplate::parse_for("C:/rec/%path/%s", Container::Fmp4, Platform::Windows).is_ok());
}

#[test]
fn playback_needs_microseconds_and_a_warning_asks_for_a_zone() {
    let template = parse("%path/%Y%m%d%H%M%S").unwrap();
    assert_eq!(template.check_playback(), Err(TemplateError::NoMicros));
    assert!(template.warning().unwrap().contains("%z"));
    assert_eq!(parse("%path/%s").unwrap().warning(), None);
}

#[test]
fn refusals_name_the_key_and_no_value() {
    let message = parse("/secret-directory/%path").unwrap_err().to_string();
    assert!(message.starts_with("record.path "), "{message}");
    assert!(!message.contains("secret"), "{message}");
}

#[test]
fn the_extension_follows_the_container() {
    for (container, extension) in [(Container::Fmp4, ".mp4"), (Container::MpegTs, ".ts")] {
        let template = PathTemplate::parse("%path_%s", container).unwrap();
        assert_eq!(template.parts[0].last(), Some(&Token::Text(extension.to_owned())));
    }
}

#[test]
fn a_percent_that_starts_no_variable_is_itself() {
    let template = parse("%path/%q_%s_%").unwrap();
    assert_eq!(template.parts[1][0], Token::Text("%q_".to_owned()));
}

#[test]
fn the_resolution_is_a_microsecond_with_f_and_a_second_without() {
    use std::time::Duration;
    assert_eq!(parse(DEFAULT).unwrap().resolution(), Duration::from_micros(1));
    assert_eq!(parse("./r/%path/%Y-%m-%d_%H-%M-%S_%z").unwrap().resolution(), Duration::from_secs(1));
}
