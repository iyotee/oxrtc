#![allow(clippy::expect_used, clippy::indexing_slicing)]

use oxrtc_core::auth::{Action, Protocol};

use super::*;

fn read(yaml: &str) -> Result<HttpBackendConfig, ConfigError> {
    let root: Value = serde_norway::from_str(yaml).expect("yaml");
    let section = AuthSection::from_root(&root)?.expect("an auth section");
    HttpBackendConfig::from_section(&section)
}

#[test]
fn the_defaults_are_mediamtx_s_timeout_and_a_question_per_request() {
    let config = read("auth: {method: http, http: {url: 'http://127.0.0.1:9000/a'}}").expect("read");
    assert_eq!(config.timeout, Duration::from_secs(10));
    assert_eq!((config.cache_ttl, config.deny_cache_ttl), (Duration::ZERO, Duration::ZERO));
    assert_eq!(config.max_in_flight, 32);
    assert!(config.ask_without_credentials);
    assert!(!config.extended && config.pin.is_none() && config.headers.is_empty());
    assert!(config.warnings().is_empty(), "loopback");
}

#[test]
fn mediamtx_s_three_keys_are_read_under_their_own_names() {
    let pin = "AB:".repeat(31) + "AB";
    let config = read(&format!(
        "authMethod: http\nauthHTTPAddress: https://auth.lan/check\nauthHTTPFingerprint: '{pin}'\nauthHTTPExclude: [{{action: metrics}}, {{action: read, path: '~^pub'}}]"
    ))
    .expect("read");
    assert_eq!(config.pin, Some(Pin([0xab; 32])));
    assert!(config.exclude.find(Action::Metrics, "", Protocol::Http).is_some());
    assert!(config.exclude.find(Action::Read, "public", Protocol::Rtsp).is_some());
    assert!(config.exclude.find(Action::Read, "private", Protocol::Rtsp).is_none());
    assert!(config.exclude.find(Action::Publish, "public", Protocol::Rtsp).is_none());
}

#[test]
fn every_refusal_names_its_key_and_never_the_value() {
    for (yaml, key) in [
        ("{url: 'ftp://h/a'}", "auth.http.url"),
        ("{url: 'http://user:s3cret@h/a'}", "auth.http.url"),
        ("{url: 'http:///a'}", "auth.http.url"),
        ("{url: 'http://h/a b'}", "auth.http.url"),
        ("{url: 'http://h/a', fingerprint: zz}", "auth.http.fingerprint"),
        (
            "{url: 'http://h/a', fingerprint: '00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff'}",
            "auth.http.fingerprint",
        ),
        ("{url: 'http://h/a', timeout_ms: 99}", "auth.http.timeout_ms"),
        ("{url: 'http://h/a', max_in_flight: 0}", "auth.http.max_in_flight"),
        ("{url: 'http://h/a', max_in_flight: 257}", "auth.http.max_in_flight"),
        ("{url: 'http://h/a', cache_ttl_ms: -1}", "auth.http.cache_ttl_ms"),
        ("{url: 'http://h/a', retries: 3}", "auth.http.retries"),
        ("{url: 'http://h/a', headers: {Host: s3cret}}", "auth.http.headers.Host"),
        ("{url: 'http://h/a', headers: {'X-A': \"s3cret\\r\\nX-B: 1\"}}", "auth.http.headers.XA"),
        ("{url: 'http://h/a', headers: {'a b': s3cret}}", "auth.http.headers"),
        ("{url: 'http://h/a', exclude: [{action: fly}]}", "auth.http.exclude[0]"),
        ("{url: 'http://h/a', exclude: {action: api}}", "auth.http.exclude"),
    ] {
        let error = read(&format!("auth: {{method: http, http: {yaml}}}")).expect_err(yaml);
        assert_eq!(error.key, key, "{yaml}");
        assert!(!error.to_string().contains("s3cret"), "{error}");
    }
}

#[test]
fn http_beyond_this_machine_is_said_at_start() {
    for (url, warned) in [
        ("http://auth.lan/a", true),
        ("http://192.168.1.2:8/a", true),
        ("https://auth.lan/a", false),
        ("http://localhost:8/a", false),
        ("http://[::1]:8/a", false),
        ("http://127.1.2.3/a", false),
    ] {
        assert_eq!(!HttpBackendConfig::new(url).warnings().is_empty(), warned, "{url}");
    }
}

#[test]
fn the_debug_output_shows_neither_the_url_nor_a_header() {
    let mut config = HttpBackendConfig::new("http://h/hook/s3cret");
    config.headers.push(("Authorization".into(), "Bearer s3cret".into()));
    assert!(!format!("{config:?}").contains("s3cret"));
}
