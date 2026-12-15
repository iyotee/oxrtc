#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::config::parse;

fn section(yaml: &str) -> ProfilingSection {
    parse(&format!("profiling: {yaml}\n")).unwrap().0.profiling
}

#[test]
fn the_section_is_off_by_default_and_asks_for_nothing_while_off() {
    let off = ProfilingSection::default();
    assert!(!off.enabled);
    assert_eq!(off.max_seconds, 60);
    assert_eq!(off.auth().unwrap(), None);
    // An absent section is the default; credentials alone do not turn it on.
    assert_eq!(section("{token: t}").auth().unwrap(), None);
}

#[test]
fn every_key_is_read() {
    let s = section("{enabled: true, listen: ' 127.0.0.1:9999 ', token: t, username: u, password: p, max_seconds: 20}");
    assert!(s.enabled);
    assert_eq!(s.listen, "127.0.0.1:9999");
    assert_eq!((s.token.as_deref(), s.username.as_deref(), s.password.as_deref()), (Some("t"), Some("u"), Some("p")));
    assert_eq!(s.max_seconds, 20);
    assert!(!s.allow_unauthenticated);
}

#[test]
fn a_profiler_without_a_credential_is_refused_unless_the_file_says_so() {
    let error = section("{enabled: true}").auth().unwrap_err().to_string();
    assert!(error.contains("profiling.token") && error.contains("allow_unauthenticated"), "{error}");
    assert_eq!(section("{enabled: true, allow_unauthenticated: true}").auth().unwrap(), Some(Auth::Unauthenticated));
}

#[test]
fn a_half_credential_is_refused() {
    assert!(
        section("{enabled: true, username: u}").auth().unwrap_err().to_string().contains("without profiling.password")
    );
    assert!(
        section("{enabled: true, password: p}").auth().unwrap_err().to_string().contains("without profiling.username")
    );
}

#[test]
fn a_token_or_a_user_and_password_is_a_credential() {
    let bearer = section("{enabled: true, token: t}").auth().unwrap().unwrap();
    assert!(matches!(bearer, Auth::Credentials { basic: None, bearer: Some(_) }));
    let basic = section("{enabled: true, username: u, password: p}").auth().unwrap().unwrap();
    assert!(matches!(basic, Auth::Credentials { basic: Some(_), bearer: None }));
}

#[test]
fn the_longest_capture_is_bounded_and_a_wrong_type_is_named() {
    assert_eq!(section("{max_seconds: 60}").max_seconds, 60);
    for bad in ["{max_seconds: 61}", "{max_seconds: 0}", "{max_seconds: x}"] {
        let error = parse(&format!("profiling: {bad}\n")).unwrap_err().to_string();
        assert!(error.contains("profiling.max_seconds"), "{bad}: {error}");
    }
    let error = parse("profiling: {enabled: 'yes'}\n").unwrap_err().to_string();
    assert!(error.contains("profiling.enabled"), "{error}");
}

#[test]
fn an_unknown_key_is_a_warning_and_the_debug_form_hides_the_secrets() {
    let (config, warnings) =
        parse("profiling: {enabled: true, token: hunter2, password: hunter3, speed: 1}\n").unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("profiling.speed"), "{warnings:?}");
    let shown = format!("{:?}", config.profiling);
    assert!(!shown.contains("hunter"), "{shown}");
}
