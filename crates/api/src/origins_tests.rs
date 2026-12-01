#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use axum::http::{HeaderMap, HeaderValue, header};

use super::*;

fn page(origin: &str, host: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, HeaderValue::from_str(host).unwrap());
    headers.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
    headers
}

fn listed(entries: &[&str]) -> OriginPolicy {
    OriginPolicy::from_list(entries.iter().copied()).unwrap()
}

#[test]
fn an_origin_is_a_scheme_a_host_and_a_port_and_nothing_else() {
    for good in [
        "http://nvr.lan:8123",
        "https://ha.example",
        "HTTPS://HA.Example",
        "http://192.168.1.5",
        "http://[::1]:8080",
        "https://*.example.org",
        "chrome-extension://abcdef",
        "http://a-b.c:65535",
        // MediaMTX 1.21.3 takes a `*` anywhere in a host, and a browser sends
        // a host name with `_` (measured, ORIGINS review).
        "http://192.168.1.*:8123",
        "http://*:9123",
        "http://cam*.lan",
        "http://a.*.example",
        "http://home_assistant:8123",
    ] {
        assert!(Origin::parse(good).is_ok(), "{good}");
    }
    for bad in [
        "",
        "null",
        "*",
        "nvr.lan:8123",
        "http://",
        "http://nvr.lan/",
        "http://nvr.lan/path",
        "http://u:p@nvr.lan",
        "http://nvr.lan?q",
        "http://nvr.lan#f",
        "http://nvr.lan:0",
        "http://nvr.lan:65536",
        "http://nvr.lan:",
        "http://nvr.lan:80a",
        "http://nvr..lan",
        "http://.nvr.lan",
        "http://nvr lan",
        "http://*.",
        "http://*:*",
        "http://[::*]",
        "http://*.[::1]",
        "http://a.b*c.d:x",
        "http://[::1",
        "http://[zz]",
        "http://[::1]x",
        "1http://a",
        "ht tp://a",
    ] {
        assert!(Origin::parse(bad).is_err(), "{bad}");
    }
    let long = format!("http://{}.example", "a".repeat(MAX_ORIGIN_BYTES));
    assert!(Origin::parse(&long).is_err());
    // Written back as a browser writes it, the wildcard kept.
    assert_eq!(Origin::parse("HTTPS://HA.Example:8443").unwrap().to_string(), "https://ha.example:8443");
    assert_eq!(Origin::parse("https://*.Example.org").unwrap().to_string(), "https://*.example.org");
}

#[test]
fn a_listed_origin_is_let_in_with_its_default_port_and_others_are_not() {
    let policy = listed(&["http://nvr.lan:8123", "https://ha.example"]);
    let host = "192.168.1.5:1984";
    assert!(policy.allows(&page("http://nvr.lan:8123", host)));
    assert!(policy.allows(&page("https://ha.example", host)));
    // A port left out is the scheme's default, written or not.
    assert!(policy.allows(&page("https://ha.example:443", host)));
    assert!(listed(&["https://ha.example:443"]).allows(&page("https://ha.example", host)));
    for refused in [
        "http://nvr.lan",
        "http://nvr.lan:8124",
        "https://nvr.lan:8123",
        "http://ha.example",
        "https://ha.example:8443",
        "https://evil.ha.example",
        "https://ha.example.evil",
        "null",
        "http://nvr.lan:8123/",
        "http://u@nvr.lan:8123",
    ] {
        assert!(!policy.allows(&page(refused, host)), "{refused}");
        assert!(policy.listed(&page(refused, host)).is_none(), "{refused}");
    }
    // The server's own pages are still let in, as under the default.
    assert!(policy.allows(&page("http://192.168.1.5:1984", host)));
    assert!(policy.allows(&page("http://192.168.1.5:8123", "192.168.1.5")));
    // A program sends no Origin.
    let mut program = HeaderMap::new();
    program.insert(header::HOST, HeaderValue::from_static("192.168.1.5:1984"));
    assert!(policy.allows(&program));
    // The value echoed is the page's own.
    let headers = page("http://NVR.lan:8123", host);
    assert_eq!(policy.listed(&headers).unwrap(), "http://NVR.lan:8123");
}

#[test]
fn a_wildcard_names_the_host_and_every_name_under_it_as_mediamtx_reads_it() {
    let policy = listed(&["https://*.example.org"]);
    let host = "127.0.0.1:1984";
    for taken in ["https://example.org", "https://a.example.org", "https://a.b.example.org"] {
        assert!(policy.listed(&page(taken, host)).is_some(), "{taken}");
    }
    for refused in [
        "https://xexample.org",
        "https://a.example.org:8443",
        "http://a.example.org",
        "https://example.org.evil",
        "https://.example.org",
    ] {
        assert!(policy.listed(&page(refused, host)).is_none(), "{refused}");
    }
    // A page cannot claim a wildcard.
    assert!(listed(&["https://*.example.org"]).listed(&page("https://*.example.org", host)).is_none());
}

#[test]
fn a_single_value_and_a_list_read_as_the_key_s_forms() {
    assert_eq!(OriginPolicy::from_scalar(""), Ok(OriginPolicy::SameHost));
    assert_eq!(OriginPolicy::from_scalar(" * "), Ok(OriginPolicy::Any));
    assert_eq!(OriginPolicy::from_scalar("same"), Ok(OriginPolicy::SameHostAndPort));
    assert_eq!(
        OriginPolicy::from_scalar("http://nvr.lan:8123"),
        Ok(OriginPolicy::Listed(vec![Origin::parse("http://nvr.lan:8123").unwrap()].into()))
    );
    assert!(OriginPolicy::from_scalar("http://nvr.lan/x").is_err());
    assert_eq!(OriginPolicy::from_list([]), Ok(OriginPolicy::SameHost));
    assert_eq!(OriginPolicy::from_list(["http://a", "*"]), Ok(OriginPolicy::Any));
    assert_eq!(OriginPolicy::from_list(["http://a", "http://b/"]).map(|_| ()), Err((1, EXPECTED)));
    let full: Vec<String> = (0..MAX_ORIGINS).map(|i| format!("http://cam{i}.lan")).collect();
    assert!(OriginPolicy::from_list(full.iter().map(String::as_str)).is_ok());
    let over: Vec<String> = (0..=MAX_ORIGINS).map(|i| format!("http://cam{i}.lan")).collect();
    assert_eq!(
        OriginPolicy::from_list(over.iter().map(String::as_str)).map(|_| ()),
        Err((MAX_ORIGINS, "at most 32 origins"))
    );
}

#[test]
fn the_framing_directive_names_this_server_and_the_listed_sites() {
    assert_eq!(Framing::default().directive(), "frame-ancestors 'self'");
    assert_eq!(Framing::from_list([]), Ok(Framing::SelfOnly));
    assert_eq!(Framing::from_list(["*"]).unwrap().directive(), "frame-ancestors *");
    let framing = Framing::from_list(["http://ha.lan:8123", "HTTPS://*.Example.org"]).unwrap();
    assert_eq!(
        framing.directive(),
        "frame-ancestors 'self' http://ha.lan:8123 https://*.example.org https://example.org"
    );
    // A policy cannot name an IPv6 address.
    assert_eq!(Framing::from_list(["http://a", "http://[::1]:8123"]).map(|_| ()).unwrap_err().0, 1);
    assert!(Framing::from_list(["http://a/b"]).is_err());
}

#[test]
fn mediamtx_s_wildcards_and_host_names_with_an_underscore_are_read_name_by_name() {
    // MediaMTX 1.21.3 with these entries (ORIGINS review, mediamtx-wild.yml):
    // all the pages below that oxrtc takes are echoed, and so are
    // http://192.168.1.evil.com:8123 and http://cam.evil.lan, its `*`
    // matching dots too; here a `*` stays within one name of the host.
    let policy = listed(&["http://192.168.1.*:8123", "http://*:9123", "http://home_assistant:8123", "http://cam*.lan"]);
    let host = "127.0.0.1:1984";
    for taken in [
        "http://192.168.1.5:8123",
        "http://10.0.0.1:9123",
        "http://anything.example:9123",
        "http://localhost:9123",
        "http://[::1]:9123",
        "http://home_assistant:8123",
        "http://HOME_ASSISTANT:8123",
        "http://cam1.lan",
        "http://cam.lan",
    ] {
        assert!(policy.listed(&page(taken, host)).is_some(), "{taken}");
        assert!(policy.allows(&page(taken, host)), "{taken}");
    }
    for refused in [
        "http://192.168.1.5:8124",
        "http://192.168.1.evil.com:8123",
        "http://192.168.1:8123",
        "https://10.0.0.1:9123",
        "http://10.0.0.1",
        "http://cam.evil.lan",
        "http://x.cam1.lan",
        "http://home_assistant:8124",
        "http://home-assistant:8123",
        "http://*:9123",
    ] {
        assert!(policy.listed(&page(refused, host)).is_none(), "{refused}");
    }
    // `*.` and a `*` within a name together.
    let policy = listed(&["https://*.cam*.example"]);
    for taken in ["https://cam.example", "https://cam2.example", "https://a.b.cam2.example"] {
        assert!(policy.listed(&page(taken, host)).is_some(), "{taken}");
    }
    for refused in ["https://example", "https://cam2.evil.example", "https://xcam.example"] {
        assert!(policy.listed(&page(refused, host)).is_none(), "{refused}");
    }
}

#[test]
fn a_frame_list_refuses_a_host_a_policy_cannot_name() {
    // Headless Edge 158 (ORIGINS review, underscore.mjs): a frame-ancestors of
    // http://*:<port> or http://*.lan:<port> lets that page frame; one of
    // http://cam*.lan:<port> or http://home_assistant:<port> is ignored and
    // the frame blocked. Refused when the file is read rather than blocked
    // in the browser.
    assert_eq!(Framing::from_list(["http://*:8123"]).unwrap().directive(), "frame-ancestors 'self' http://*:8123");
    for bad in [
        "http://cam*.lan",
        "http://home_assistant:8123",
        "http://a.*.lan",
        "https://*.*.lan",
        "http://*.*",
        "http://192.168.1.*",
    ] {
        let refused = Framing::from_list(["http://a", bad]).map(|_| ());
        assert_eq!(refused.map_err(|(at, _)| at), Err(1), "{bad}");
    }
}
