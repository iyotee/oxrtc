#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use crate::config::parse;

fn section(yaml: &str) -> MetricsSection {
    parse(&format!("metrics: {yaml}\n")).unwrap().0.metrics
}

#[test]
fn the_section_is_off_by_default_and_asks_for_nothing_while_off() {
    let off = MetricsSection::default();
    assert!(!off.enabled && off.compat && off.sessions && off.gzip);
    assert_eq!((off.max_series, off.cache_ms, off.path.as_str()), (20_000, 250, "/metrics"));
    assert_eq!(off.auth().unwrap(), None);
    assert_eq!(parse("api: {}\n").unwrap().0.metrics, off);
    // Credentials alone do not turn it on.
    assert_eq!(section("{token: t}").auth().unwrap(), None);
}

#[test]
fn every_key_is_read() {
    let s = section(
        "{enabled: true, listen: ' 127.0.0.1:9998 ', path: /m/x-1.txt, token: t, username: u, password: p, \
         allow_unauthenticated: true, compat: false, sessions: false, max_series: 50, cache_ms: 0, \
         origin: ['http://nvr.lan:3000'], gzip: false}",
    );
    assert!(s.enabled && s.allow_unauthenticated && !s.compat && !s.sessions && !s.gzip);
    assert_eq!((s.listen.as_str(), s.path.as_str()), ("127.0.0.1:9998", "/m/x-1.txt"));
    assert_eq!((s.token.as_deref(), s.username.as_deref(), s.password.as_deref()), (Some("t"), Some("u"), Some("p")));
    assert_eq!((s.max_series, s.cache_ms), (50, 0));
    assert!(matches!(s.origin, OriginPolicy::Listed(_)), "{:?}", s.origin);
    // An empty value is the default.
    let empty = section("{compat: , max_series: , cache_ms: , path: , gzip: }");
    assert_eq!(empty, MetricsSection::default());
}

#[test]
fn a_page_without_a_credential_is_refused_unless_the_file_says_so() {
    let error = section("{enabled: true}").auth().unwrap_err().to_string();
    assert!(error.contains("metrics.token") && error.contains("allow_unauthenticated"), "{error}");
    assert_eq!(section("{enabled: true, allow_unauthenticated: true}").auth().unwrap(), Some(Auth::Unauthenticated));
    assert!(parse("metrics: {enabled: true}\n").unwrap().0.metrics.auth().is_err());
}

#[test]
fn a_half_credential_is_refused_and_a_whole_one_is_taken() {
    let error = section("{enabled: true, username: u}").auth().unwrap_err().to_string();
    assert!(error.contains("without metrics.password"), "{error}");
    let error = section("{enabled: true, password: p}").auth().unwrap_err().to_string();
    assert!(error.contains("without metrics.username"), "{error}");
    let bearer = section("{enabled: true, token: t}").auth().unwrap().unwrap();
    assert!(matches!(bearer, Auth::Credentials { basic: None, bearer: Some(_) }));
    let basic = section("{enabled: true, username: u, password: p}").auth().unwrap().unwrap();
    assert!(matches!(basic, Auth::Credentials { basic: Some(_), bearer: None }));
}

#[test]
fn the_numbers_are_bounded_and_a_wrong_type_names_its_key() {
    assert_eq!(section("{max_series: 200000}").max_series, 200_000);
    assert_eq!(section("{cache_ms: 60000}").cache_ms, 60_000);
    for bad in ["{max_series: 200001}", "{max_series: 0}", "{cache_ms: 60001}", "{cache_ms: -1}", "{cache_ms: x}"] {
        let error = parse(&format!("metrics: {bad}\n")).unwrap_err().to_string();
        assert!(error.contains("metrics.max_series") || error.contains("metrics.cache_ms"), "{bad}: {error}");
    }
    for bad in ["{enabled: 'yes'}", "{compat: 1}", "{gzip: x}", "{sessions: [a]}"] {
        assert!(parse(&format!("metrics: {bad}\n")).is_err(), "{bad}");
    }
}

#[test]
fn a_path_is_a_plain_absolute_path_that_is_not_an_api_route() {
    for good in ["/metrics", "/prom", "/a/b", "/stats.txt", "/Metrics_2"] {
        assert_eq!(section(&format!("{{path: '{good}'}}")).path, good);
    }
    // A path with no leading slash gets one.
    assert_eq!(section("{path: prom}").path, "/prom");
    assert_eq!(section("{path: ''}").path, "/metrics");
    for bad in [
        "/",
        "//x",
        "/x/",
        "/a//b",
        "/a/../b",
        "/.hidden",
        "/a b",
        "/api/metrics",
        "/debug/x",
        "/static",
        "/v3/x",
        "/login",
        "/m?x=1",
        "/m#x",
        "/é",
    ] {
        let error = parse(&format!("metrics: {{path: '{bad}'}}\n")).unwrap_err().to_string();
        assert!(error.contains("metrics.path"), "{bad}: {error}");
    }
    let long = format!("/{}", "a".repeat(MAX_PATH_BYTES));
    assert!(parse(&format!("metrics: {{path: '{long}'}}\n")).is_err());
}

#[test]
fn an_origin_follows_the_rules_of_the_apis_and_a_bad_one_names_its_place() {
    assert!(matches!(section("{origin: '*'}").origin, OriginPolicy::Any));
    let error = parse("metrics: {origin: ['http://ok.lan', 'http://x/path']}\n").unwrap_err().to_string();
    assert!(error.contains("metrics.origin[1]"), "{error}");
}

#[test]
fn an_unknown_key_is_a_warning_and_the_debug_form_hides_the_secrets() {
    let (config, warnings) = parse("metrics: {enabled: true, token: hunter2, password: hunter3, speed: 1}\n").unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("metrics.speed"), "{warnings:?}");
    let shown = format!("{:?}", config.metrics);
    assert!(!shown.contains("hunter"), "{shown}");
}
