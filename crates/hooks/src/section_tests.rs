#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::BTreeMap;

use super::*;
use crate::config::RawEndpoint;

fn endpoint(name: &str, url: &str) -> Endpoint {
    Endpoint::build(name, RawEndpoint { url: Some(url.to_owned()), ..RawEndpoint::default() }).unwrap()
}

fn with(endpoints: Vec<Endpoint>) -> HooksConfig {
    HooksConfig { endpoints, ..HooksConfig::default() }
}

fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let map: BTreeMap<String, String> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    move |name| map.get(name).cloned()
}

#[test]
fn no_endpoint_is_no_engine() {
    let config = HooksConfig::default();
    assert!(!config.is_active());
    assert_eq!(config.server_name, "oxrtc");
    assert!(config.check().is_ok());
}

#[test]
fn the_endpoint_regex_and_name_limits_each_have_a_test_that_hits_it() {
    let many: Vec<Endpoint> = (0..=MAX_ENDPOINTS).map(|n| endpoint(&format!("e{n}"), "http://h/x")).collect();
    assert_eq!(with(many).check().unwrap_err().key, "endpoints");
    let ok: Vec<Endpoint> = (0..MAX_ENDPOINTS).map(|n| endpoint(&format!("e{n}"), "http://h/x")).collect();
    assert!(with(ok).check().is_ok());
    let mut sugared: Vec<Endpoint> = (0..=MAX_RULES).map(|n| endpoint(&format!("s{n}"), "http://h/x")).collect();
    for e in &mut sugared {
        e.sugar = true;
    }
    assert_eq!(with(sugared).check().unwrap_err().key, "streams");
    let regexes: Vec<Endpoint> = (0..=MAX_REGEXES)
        .map(|n| {
            let raw = RawEndpoint {
                url: Some("http://h/x".into()),
                streams: Some(vec![format!("~^cam{n}$")]),
                ..RawEndpoint::default()
            };
            let mut e = Endpoint::build(&format!("r{n}"), raw).unwrap();
            e.sugar = true;
            e
        })
        .collect();
    assert!(with(regexes[..MAX_REGEXES].to_vec()).check().is_ok());
    assert_eq!(with(regexes).check().unwrap_err().key, "streams");
    let twice = with(vec![endpoint("a", "http://h/x"), endpoint("a", "http://h/y")]);
    assert_eq!(twice.check().unwrap_err().key, "endpoints");
}

#[test]
fn the_environment_is_read_once_and_a_missing_variable_is_named() {
    let mut raw = RawEndpoint { url: Some("http://h/x".into()), ..RawEndpoint::default() };
    raw.headers_env = vec![("Authorization".into(), "NVR_AUTH".into())];
    raw.secret_env = Some("NVR_SECRET".into());
    raw.secret_env_next = Some("NVR_SECRET_NEXT".into());
    let config = with(vec![Endpoint::build("nvr", raw).unwrap()]);

    let resolved = config
        .resolve_env(&env(&[
            ("NVR_AUTH", "Bearer abc"),
            ("NVR_SECRET", "whsec_MDEyMzQ1Njc4OWFiY2RlZjAxMjM="),
            ("NVR_SECRET_NEXT", "a-raw-secret-of-16+"),
        ]))
        .unwrap();
    assert_eq!(resolved[0].headers, vec![("Authorization".to_owned(), "Bearer abc".to_owned())]);
    assert_eq!(resolved[0].secrets.len(), 2);
    assert_eq!(resolved[0].secrets[0].key(), b"0123456789abcdef0123");
    assert_eq!(resolved[0].values.len(), 3);

    let error = config.resolve_env(&env(&[("NVR_AUTH", "x"), ("NVR_SECRET", "a-raw-secret-of-16+")])).unwrap_err();
    assert_eq!(error.key, "endpoints.nvr.secret_env_next");
    assert!(error.reason.contains("NVR_SECRET_NEXT") && error.reason.contains("not set"));
    let error = config.resolve_env(&env(&[])).unwrap_err();
    assert_eq!((error.key.as_str(), error.reason.contains("NVR_AUTH")), ("endpoints.nvr.headers_env", true));
    let error = config.resolve_env(&env(&[("NVR_AUTH", "  ")])).unwrap_err();
    assert!(error.reason.contains("empty"));
}

#[test]
fn a_bad_value_is_refused_without_saying_what_it_was() {
    let mut raw = RawEndpoint { url: Some("http://h/x".into()), ..RawEndpoint::default() };
    raw.secret_env = Some("S".into());
    raw.headers_env = vec![("X-K".into(), "K".into())];
    let config = with(vec![Endpoint::build("nvr", raw).unwrap()]);
    let error = config.resolve_env(&env(&[("S", "tooshortSECRET"), ("K", "v")])).unwrap_err();
    assert_eq!(error.key, "endpoints.nvr.secret_env");
    assert!(!error.to_string().contains("tooshortSECRET"));
    let error = config.resolve_env(&env(&[("S", "a-raw-secret-of-16+"), ("K", "a\r\nX-Evil: 1")])).unwrap_err();
    assert_eq!(error.key, "endpoints.nvr.headers_env");
    assert!(!error.to_string().contains("Evil"));
}

fn listeners() -> Vec<(String, u16)> {
    vec![(String::new(), 1984), ("192.168.1.5".into(), 8554), ("127.0.0.1".into(), 8555)]
}

#[test]
fn an_endpoint_that_calls_the_servers_own_listener_is_refused_unless_allowed() {
    for url in [
        "http://127.0.0.1:1984/x",
        "http://localhost:1984/x",
        "http://[::1]:1984/x",
        "http://192.168.1.5:8554/x",
        "http://127.0.0.1:8555/x",
        "http://localhost:8555/x",
        // Other spellings that reach this machine.
        "http://0.0.0.0:8555/x",
        "http://[::]:1984/x",
        "http://[::ffff:127.0.0.1]:8555/x",
        "http://[::ffff:192.168.1.5]:8554/x",
        "http://localhost.:1984/x",
        "http://LOCALHOST:1984/x",
    ] {
        let config = with(vec![endpoint("loop", url)]);
        let error = config.check_self(&listeners()).unwrap_err();
        assert_eq!(error.key, "endpoints.loop.url", "{url}");
        let mut allowed = config;
        allowed.allow_self = true;
        assert!(allowed.check_self(&listeners()).is_ok());
    }
    for url in [
        "http://127.0.0.1:7998/x",
        "http://192.168.1.5:1984/x",
        "http://hooks.example.net:1984/x",
        "http://192.168.1.6:8554/x",
    ] {
        assert!(with(vec![endpoint("ok", url)]).check_self(&listeners()).is_ok(), "{url}");
    }
}
