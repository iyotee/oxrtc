#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

fn raw(url: &str) -> RawEndpoint {
    RawEndpoint { url: Some(url.to_owned()), ..RawEndpoint::default() }
}

fn refused(raw: RawEndpoint) -> ConfigError {
    Endpoint::build("e", raw).unwrap_err()
}

#[test]
fn an_endpoint_with_only_a_url_runs_on_the_defaults() {
    let e = Endpoint::build("nvr", raw("http://127.0.0.1:7998/hooks/oxrtc")).unwrap();
    assert_eq!(e.method, Method::Post);
    assert!(e.events.is_default() && e.streams.is_any());
    assert_eq!(e.body, Body::Json);
    assert_eq!(e.content_type.as_deref(), Some("application/json"));
    assert_eq!(e.timeout_ms, 5000);
    assert_eq!(e.connect_timeout_ms, 2000);
    assert_eq!((e.retries, e.retry_max_ms, e.retry_window_seconds), (4, 60_000, 300));
    assert_eq!((e.concurrency, e.queue, e.rate_per_second), (4, 256, 50));
    assert!(e.ordered && e.on_full == OnFull::DropOldest && e.batch.is_none() && !e.sugar);
    assert_eq!(e.url.to_string(), "http://127.0.0.1:7998/...");
}

#[test]
fn the_defaults_are_inside_their_ranges() {
    for (default, min, max) in [
        limits::KEEPALIVE_SECONDS,
        limits::UNWATCHED_SECONDS,
        limits::SOURCE_FAILED_AFTER,
        limits::SHUTDOWN_FLUSH_MS,
        limits::MAX_IN_FLIGHT,
        limits::TIMEOUT_MS,
        limits::CONNECT_TIMEOUT_MS,
        limits::RETRIES,
        limits::RETRY_MAX_MS,
        limits::RETRY_WINDOW_SECONDS,
        limits::CONCURRENCY,
        limits::QUEUE,
        limits::RATE_PER_SECOND,
        limits::BATCH_MAX,
        limits::BATCH_WAIT_MS,
    ] {
        assert!((min..=max).contains(&default), "{default} not in {min}..={max}");
    }
}

#[test]
fn the_url_is_required_and_checked_without_being_quoted() {
    assert_eq!(refused(RawEndpoint::default()).key, "url");
    let e = refused(raw("ftp://SECRETTOKEN@h/x"));
    assert_eq!(e.key, "url");
    assert!(!e.to_string().contains("SECRETTOKEN"));
    assert_eq!(refused(raw("http://{stream}.example.net/")).key, "url");
}

#[test]
fn a_get_has_no_body_and_the_others_may_have_one() {
    let mut r = raw("http://h/x");
    r.method = Some(Method::Get);
    let e = Endpoint::build("e", r.clone()).unwrap();
    assert_eq!((e.body, e.content_type), (Body::None, None));
    r.body = Some("json".into());
    assert_eq!(refused(r).key, "body");
    let mut r = raw("http://h/x");
    r.method = Some(Method::Put);
    r.body = Some("form".into());
    let e = Endpoint::build("e", r).unwrap();
    assert_eq!(e.body, Body::Form);
    assert_eq!(e.content_type.as_deref(), Some("application/x-www-form-urlencoded"));
}

#[test]
fn a_body_template_goes_with_body_template_and_takes_its_context_from_the_content_type() {
    let mut r = raw("http://h/x");
    r.body = Some("template".into());
    assert_eq!(refused(r.clone()).key, "body");
    r.body_template = Some(r#"{"text": "{event} {stream}"}"#.into());
    r.content_type = Some("application/json".into());
    let e = Endpoint::build("e", r.clone()).unwrap();
    let Body::Template(t) = &e.body else { panic!("{:?}", e.body) };
    assert_eq!(t.context(), Context::Json);
    r.content_type = None;
    let Body::Template(t) = Endpoint::build("e", r.clone()).unwrap().body else { panic!() };
    assert_eq!(t.context(), Context::Text);
    r.body = Some("json".into());
    assert_eq!(refused(r.clone()).key, "body_template");
    r.body = Some("template".into());
    r.body_template = Some("{nope}".into());
    assert_eq!(refused(r).key, "body_template");
    let mut r = raw("http://h/x");
    r.content_type = Some("not a type".into());
    assert_eq!(refused(r).key, "content_type");
}

#[test]
fn headers_are_checked_and_the_server_keeps_its_own() {
    let mut r = raw("http://h/x");
    r.headers = vec![("X-Site".into(), "home {stream}".into())];
    r.headers_env = vec![("Authorization".into(), "NVR_HOOK_AUTH".into())];
    let e = Endpoint::build("e", r).unwrap();
    assert_eq!(e.headers.len(), 1);
    assert_eq!(e.headers_env, vec![("Authorization".to_owned(), "NVR_HOOK_AUTH".to_owned())]);
    for bad in [
        "Host",
        "content-length",
        "Content-Type",
        "Transfer-Encoding",
        "webhook-id",
        "X-Oxrtc-Event",
        "a b",
        "a:b",
        "",
        "é",
    ] {
        let mut r = raw("http://h/x");
        r.headers = vec![(bad.into(), "v".into())];
        assert_eq!(refused(r).key, "headers", "{bad}");
    }
    let mut r = raw("http://h/x");
    r.headers = vec![("X-A".into(), "a\r\nX-B: b".into())];
    assert_eq!(refused(r).key, "headers");
    let mut r = raw("http://h/x");
    r.headers = vec![("X-A".into(), "{error|raw}".into())];
    assert_eq!(refused(r).key, "headers");
    let mut r = raw("http://h/x");
    r.headers = vec![("X-A".into(), "1".into()), ("x-a".into(), "2".into())];
    assert_eq!(refused(r).key, "headers");
    let mut r = raw("http://h/x");
    r.headers = vec![("X-A".into(), "1".into())];
    r.headers_env = vec![("x-a".into(), "VAR".into())];
    assert_eq!(refused(r).key, "headers_env");
    let mut r = raw("http://h/x");
    r.headers_env = vec![("X-A".into(), "not a var".into())];
    assert_eq!(refused(r).key, "headers_env");
    let mut r = raw("http://h/x");
    r.headers = (0..=MAX_HEADERS).map(|n| (format!("X-{n}"), "v".to_owned())).collect();
    assert_eq!(refused(r).key, "headers");
}

#[test]
fn the_secret_variables_are_names_and_the_next_needs_the_first() {
    let mut r = raw("http://h/x");
    r.secret_env = Some("NVR_HOOK_SECRET".into());
    r.secret_env_next = Some("NVR_HOOK_SECRET_NEXT".into());
    assert!(Endpoint::build("e", r).is_ok());
    let mut r = raw("http://h/x");
    r.secret_env = Some("whsec_abcdefabcdefabcdefabcdef".into());
    let e = refused(r);
    assert_eq!(e.key, "secret_env");
    assert!(!e.to_string().contains("abcdef"));
    let mut r = raw("http://h/x");
    r.secret_env_next = Some("NEXT".into());
    assert_eq!(refused(r).key, "secret_env_next");
}

#[test]
fn batch_needs_a_json_body() {
    let mut r = raw("http://h/x");
    r.batch_max = Some(10);
    let e = Endpoint::build("e", r.clone()).unwrap();
    assert_eq!(e.batch, Some(Batch { max: 10, wait_ms: 200 }));
    r.body = Some("form".into());
    assert_eq!(refused(r).key, "batch");
    let mut r = raw("http://h/x");
    r.batch_wait_ms = Some(500);
    assert_eq!(Endpoint::build("e", r).unwrap().batch, Some(Batch { max: 50, wait_ms: 500 }));
}

#[test]
fn tls_keys_need_https_and_do_not_mix_verifying_with_not() {
    let pin = "ab:cd:ef:01:23:45:67:89:ab:cd:ef:01:23:45:67:89:ab:cd:ef:01:23:45:67:89:ab:cd:ef:01:23:45:67:89";
    let mut r = raw("https://h/x");
    r.tls_pin_sha256 = Some(pin.into());
    r.tls_ca_file = Some("/etc/oxrtc/ca.pem".into());
    let e = Endpoint::build("e", r.clone()).unwrap();
    assert_eq!(e.tls.pin_sha256.map(|p| p[0]), Some(0xab));
    assert_eq!(e.tls.ca_file.as_deref(), Some("/etc/oxrtc/ca.pem"));
    let plain = pin.replace(':', "").to_uppercase();
    r.tls_pin_sha256 = Some(plain);
    assert!(Endpoint::build("e", r.clone()).is_ok());
    r.tls_pin_sha256 = Some("abcd".into());
    assert_eq!(refused(r.clone()).key, "tls.pin_sha256");
    r.tls_pin_sha256 = Some(pin.into());
    r.tls_insecure = Some(true);
    assert_eq!(refused(r).key, "tls.insecure");
    let mut r = raw("https://h/x");
    r.tls_insecure = Some(true);
    assert!(Endpoint::build("e", r).unwrap().tls.insecure);
    let mut r = raw("http://h/x");
    r.tls_insecure = Some(false);
    assert_eq!(refused(r).key, "tls");
}

#[test]
fn the_connect_timeout_cannot_pass_the_timeout() {
    let mut r = raw("http://h/x");
    r.timeout_ms = Some(1000);
    r.connect_timeout_ms = Some(1001);
    assert_eq!(refused(r.clone()).key, "connect_timeout_ms");
    r.connect_timeout_ms = Some(1000);
    assert!(Endpoint::build("e", r).is_ok());
}

#[test]
fn events_and_streams_are_parsed_into_selectors() {
    let mut r = raw("http://h/x");
    r.events = Some(vec!["reader.*".into()]);
    r.streams = Some(vec!["cam*".into(), r"~^door(\d+)$".into()]);
    let e = Endpoint::build("e", r).unwrap();
    assert!(e.events.matches_name("reader.started") && !e.events.matches_name("stream.demand"));
    assert_eq!(e.streams.select("door7"), Some(vec!["7".to_owned()]));
    let mut r = raw("http://h/x");
    r.events = Some(vec!["reader.start".into()]);
    assert_eq!(refused(r).key, "events");
    let mut r = raw("http://h/x");
    r.streams = Some(vec!["~(".into()]);
    assert_eq!(refused(r).key, "streams");
}

#[test]
fn an_error_can_be_put_under_a_longer_key() {
    assert_eq!(ConfigError::new("url", "x").under("endpoints.nvr").to_string(), "endpoints.nvr.url: x");
}

#[test]
fn every_number_is_held_to_its_range_naming_the_key_and_never_the_value() {
    type Set = fn(&mut RawEndpoint, u32);
    let cases: [(&str, limits::Range, Set); 9] = [
        ("timeout_ms", limits::TIMEOUT_MS, |r, v| r.timeout_ms = Some(v)),
        ("connect_timeout_ms", limits::CONNECT_TIMEOUT_MS, |r, v| r.connect_timeout_ms = Some(v)),
        ("retries", limits::RETRIES, |r, v| r.retries = Some(v)),
        ("retry_max_ms", limits::RETRY_MAX_MS, |r, v| r.retry_max_ms = Some(v)),
        ("retry_window_seconds", limits::RETRY_WINDOW_SECONDS, |r, v| r.retry_window_seconds = Some(v)),
        ("concurrency", limits::CONCURRENCY, |r, v| r.concurrency = Some(v)),
        ("queue", limits::QUEUE, |r, v| r.queue = Some(v)),
        ("rate_per_second", limits::RATE_PER_SECOND, |r, v| r.rate_per_second = Some(v)),
        ("batch.max", limits::BATCH_MAX, |r, v| r.batch_max = Some(v)),
    ];
    for (key, (_, min, max), set) in cases {
        for ok in [min, max] {
            let mut r = raw("http://h/x");
            set(&mut r, ok);
            // The connection deadline is held against the whole one: keep them apart.
            if key == "timeout_ms" {
                r.connect_timeout_ms = Some(100);
            } else if key == "connect_timeout_ms" {
                r.timeout_ms = Some(limits::TIMEOUT_MS.2);
            }
            Endpoint::build("e", r).unwrap_or_else(|e| panic!("{key}={ok}: {e}"));
        }
        for bad in [min.checked_sub(1), max.checked_add(1)].into_iter().flatten() {
            let mut r = raw("http://h/x");
            set(&mut r, bad);
            let e = refused(r);
            assert_eq!(e.key, key, "{bad}");
            assert!(e.reason.contains(&min.to_string()) && e.reason.contains(&max.to_string()), "{e}");
        }
    }
    let mut r = raw("http://h/x");
    r.batch_wait_ms = Some(limits::BATCH_WAIT_MS.2 + 1);
    assert_eq!(refused(r).key, "batch.wait_ms");
}
