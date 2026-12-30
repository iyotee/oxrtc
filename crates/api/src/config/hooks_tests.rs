#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

fn read(text: &str) -> Result<(HooksConfig, Vec<String>), ConfigError> {
    let value: Value = serde_norway::from_str(text).unwrap();
    let mut warnings = Vec::new();
    parse(&value, &mut warnings).map(|h| (h, warnings))
}

fn refused(text: &str) -> String {
    read(text).unwrap_err().to_string()
}

#[test]
fn no_section_and_an_empty_one_are_no_hooks() {
    let (hooks, said) = read("").unwrap();
    assert!(!hooks.is_active() && said.is_empty());
    assert_eq!(hooks, HooksConfig::default());
    assert_eq!(read("{}").unwrap().0, HooksConfig::default());
}

#[test]
fn a_full_endpoint_is_read_key_by_key() {
    let text = r#"
server_name: garage
keepalive_seconds: 30
unwatched_seconds: 10
source_failed_after: 5
reader_kinds: [rtsp, webrtc]
shutdown_flush_ms: 500
max_in_flight: 8
allow_self: true
endpoints:
  nvr:
    url: https://nvr.example.net/hooks/oxrtc?token=SECRETTOKEN
    method: put
    events: ["stream.*", "reader.*"]
    streams: ["cam*", "~^door(\\d+)$"]
    body: template
    body_template: '{"text": "{event} {stream}"}'
    content_type: application/json
    headers: {X-Site: home}
    headers_env: {Authorization: NVR_HOOK_AUTH}
    secret_env: NVR_HOOK_SECRET
    secret_env_next: NVR_HOOK_SECRET_NEXT
    timeout_ms: 4000
    connect_timeout_ms: 1000
    retries: 2
    retry_max_ms: 30000
    retry_window_seconds: 120
    concurrency: 2
    ordered: false
    queue: 64
    on_full: drop_new
    rate_per_second: 10
    tls: {pin_sha256: "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff", insecure: false}
"#;
    let (hooks, said) = read(text).unwrap();
    assert!(said.is_empty(), "{said:?}");
    assert_eq!((hooks.server_name.as_str(), hooks.keepalive_seconds, hooks.unwatched_seconds), ("garage", 30, 10));
    assert_eq!((hooks.source_failed_after, hooks.shutdown_flush_ms, hooks.max_in_flight), (5, 500, 8));
    assert!(hooks.allow_self && hooks.is_active());
    assert_eq!(hooks.reader_kinds, ["rtsp", "webrtc"]);
    let e = &hooks.endpoints[0];
    assert_eq!((e.name.as_str(), e.method, e.timeout_ms, e.retries, e.queue), ("nvr", Method::Put, 4000, 2, 64));
    assert!(!e.ordered && e.on_full == OnFull::DropNew);
    assert_eq!(e.url.to_string(), "https://nvr.example.net/...");
    assert!(!format!("{hooks:?}").contains("SECRETTOKEN"));
}

#[test]
fn a_stream_hook_is_a_rule_and_mediamtxs_camel_case_name_is_the_same_key() {
    let (hooks, said) = read(
        "endpoints:\n  zz: {url: 'http://h/z'}\n  aa: {url: 'http://h/a'}\nstreams:\n  cam1:\n    on_read: http://h/r?p=$MTX_PATH\n    runOnUnread: [http://h/u1, http://h/u2]\n",
    )
    .unwrap();
    assert!(said.is_empty(), "{said:?}");
    let names: Vec<&str> = hooks.endpoints.iter().map(|e| e.name.as_str()).collect();
    // The written endpoints in name order, then the compiled ones in file order.
    assert_eq!(names, ["aa", "zz", "cam1.runOnRead", "cam1.runOnUnread#1", "cam1.runOnUnread#2"]);
    assert!(hooks.endpoints[2].sugar && !hooks.endpoints[0].sugar);
}

#[test]
fn a_command_and_a_gate_are_refused_naming_the_key_and_never_the_value() {
    let said = refused("streams:\n  cam1:\n    runOnRead: curl -k http://x/$MTX_PATH?t=SECRETARG\n");
    assert!(said.contains("streams.cam1.runOnRead") && said.contains("curl"), "{said}");
    assert!(!said.contains("SECRETARG"), "{said}");
    let said = refused("streams:\n  cam1:\n    on_demand: http://h/wake\n");
    assert!(said.contains("on_demand") || said.contains("runOnDemand"), "{said}");
}

#[test]
fn a_bad_value_names_its_key_and_never_the_value() {
    for (text, key) in [
        ("endpoints:\n  a: {url: 'ftp://SECRETTOKEN@h/x'}\n", "hooks.endpoints.a.url"),
        ("endpoints:\n  a: {}\n", "hooks.endpoints.a.url"),
        ("endpoints:\n  a: {url: 'http://h/x', timeout_ms: 5}\n", "hooks.endpoints.a.timeout_ms"),
        ("endpoints:\n  a: {url: 'http://h/x', timeout_ms: zq9x}\n", "hooks.endpoints.a.timeout_ms"),
        ("endpoints:\n  a: {url: 'http://h/x', method: zq9x}\n", "hooks.endpoints.a.method"),
        ("endpoints:\n  a: {url: 'http://h/x', on_full: zq9x}\n", "hooks.endpoints.a.on_full"),
        ("endpoints:\n  a: {url: 'http://h/x', batch: {max: 0}}\n", "hooks.endpoints.a.batch.max"),
        ("endpoints:\n  a: {url: 'http://h/x', events: [zq9x]}\n", "hooks.endpoints.a.events"),
        ("endpoints:\n  'a b': {url: 'http://h/x'}\n", "hooks.endpoints.a b"),
        ("keepalive_seconds: 3\n", "hooks.keepalive_seconds"),
        ("max_in_flight: 0\n", "hooks.max_in_flight"),
        ("reader_kinds: [zq9x]\n", "hooks.reader_kinds"),
        ("server_name: \"a\\u0001b\"\n", "hooks.server_name"),
    ] {
        let said = refused(text);
        assert!(said.contains(key), "{text}: {said}");
        assert!(!said.contains("SECRETTOKEN") && !said.contains("zq9x"), "{said}");
    }
}

#[test]
fn an_unknown_key_is_a_warning_at_each_level() {
    let (_, said) = read(
        "nope: 1\nendpoints:\n  a: {url: 'http://h/x', nope: 1, batch: {nope: 1}, tls: {nope: 1}}\nstreams:\n  cam:\n    nope: x\n",
    )
    .unwrap();
    assert_eq!(said.len(), 5, "{said:?}");
    assert!(said.iter().all(|w| w.starts_with("unknown key hooks.")), "{said:?}");
}

#[test]
fn the_cross_endpoint_limits_are_held() {
    let mut text = String::from("endpoints:\n");
    for i in 0..33 {
        text.push_str(&format!("  e{i}: {{url: 'http://h/x'}}\n"));
    }
    assert!(refused(&text).contains("at most 32"));
}

#[test]
fn the_registry_has_a_row_for_every_key_and_every_stream_hook() {
    use crate::config::keys;
    for key in HOOKS_KEYS {
        assert!(keys::find(&format!("hooks.{key}")).is_some(), "hooks.{key}");
    }
    for hook in sugar::notification_keys() {
        assert!(keys::find(&format!("hooks.streams.<name>.{hook}")).is_some(), "{hook}");
    }
    let rows = keys::all().filter(|k| k.path.starts_with("hooks.streams.<name>.")).count();
    assert_eq!(rows, sugar::notification_keys().len());
}
