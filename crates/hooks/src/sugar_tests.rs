#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;
use crate::kind::EventKind;

fn hooks(items: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    items.iter().map(|(k, v)| ((*k).to_owned(), v.iter().map(|s| (*s).to_owned()).collect())).collect()
}

#[test]
fn a_hook_becomes_an_endpoint_that_receives_its_event_for_its_stream() {
    let out = compile("cam1", &hooks(&[("on_available", &["http://hass.lan:8123/api/webhook/cam1-up"])])).unwrap();
    assert_eq!(out.len(), 1);
    let e = &out[0];
    assert_eq!(e.name, "cam1.runOnAvailable");
    assert!(e.sugar && e.events.matches_name("stream.available") && !e.events.matches_name("stream.unavailable"));
    assert!(e.streams.matches("cam1") && !e.streams.matches("cam2"));
    assert_eq!(e.url.to_string(), "http://hass.lan:8123/...");
}

#[test]
fn the_camel_case_and_the_deprecated_names_are_the_same_hooks() {
    for (key, event) in [
        ("runOnRead", EventKind::ReaderStarted),
        ("on_read", EventKind::ReaderStarted),
        ("runOnReady", EventKind::StreamAvailable),
        ("on_ready", EventKind::StreamAvailable),
        ("runOnNotReady", EventKind::StreamUnavailable),
        ("runOnRecordSegmentComplete", EventKind::RecordSegmentCompleted),
        ("on_record_segment_create", EventKind::RecordSegmentCreated),
        ("on_init", EventKind::StreamCreated),
    ] {
        assert!(is_hook_key(key), "{key}");
        let out = compile("cam", &hooks(&[(key, &["http://x/h"])])).unwrap();
        assert!(out[0].events.matches_name(event.name()), "{key}");
    }
}

#[test]
fn every_hook_of_mediamtx_is_a_key_here() {
    for row in mediamtx::HOOKS {
        assert!(is_hook_key(row.hook), "{}", row.hook);
        if let Some(old) = row.deprecated_name {
            assert!(is_hook_key(old), "{old}");
        }
    }
}

#[test]
fn a_pasted_mediamtx_line_is_a_template_with_its_variables() {
    let line = "http://x/webhook?path=$MTX_PATH&reader_type=$MTX_READER_TYPE&q=$MTX_QUERY&port=$RTSP_PORT";
    let out = compile("~^cam(\\d+)$", &hooks(&[("runOnRead", &[line])])).unwrap();
    assert_eq!(out[0].streams.select("cam9"), Some(vec!["9".to_owned()]));
}

#[test]
fn several_addresses_under_one_hook_are_several_endpoints() {
    let out = compile("cam", &hooks(&[("on_read", &["http://a/1", "http://b/2"])])).unwrap();
    assert_eq!(out.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["cam.runOnRead#1", "cam.runOnRead#2"]);
    let many: Vec<&str> = vec!["http://a/1"; MAX_URLS_PER_HOOK + 1];
    assert!(compile("cam", &hooks(&[("on_read", &many)])).is_err());
}

#[test]
fn a_command_is_refused_naming_the_key_and_at_most_its_first_word() {
    for (value, shown) in [
        ("ffmpeg -i rtsp://u:SECRETPASS@h/x -c copy out.mp4", Some("ffmpeg")),
        ("python3 notify.py $MTX_PATH", Some("python3")),
        ("curl -s http://x/y", Some("curl")),
        ("hooks.slack.com/services/T000/B000/XXXXTOKEN", None),
        ("/usr/local/bin/notify --token TOKENVALUE", None),
        ("", None),
    ] {
        if value.is_empty() {
            continue;
        }
        let error = compile("cam1", &hooks(&[("runOnRead", &[value])])).unwrap_err();
        assert_eq!(error.key, "streams.cam1.runOnRead");
        let said = error.to_string();
        assert!(said.contains("command hooks are not built"), "{said}");
        assert!(!said.contains("SECRETPASS") && !said.contains("TOKEN") && !said.contains("notify.py"), "{said}");
        assert_eq!(said.contains(&format!("first word: {}", shown.unwrap_or("-"))), shown.is_some(), "{said}");
    }
}

#[test]
fn the_server_wide_and_the_gate_hooks_are_refused_with_what_to_write_instead() {
    for (key, event) in [("on_connect", "connection.opened"), ("runOnDisconnect", "connection.closed")] {
        let said = compile("cam", &hooks(&[(key, &["http://x/h"])])).unwrap_err().to_string();
        assert!(said.contains("server-wide") && said.contains(event), "{said}");
    }
    for key in ["on_demand", "runOnUnDemand"] {
        let said = compile("cam", &hooks(&[(key, &["http://x/h"])])).unwrap_err().to_string();
        assert!(
            said.contains("gate hook") && said.contains("stream.demand") || said.contains("stream.undemand"),
            "{said}"
        );
    }
}

#[test]
fn a_hook_named_in_both_spellings_is_refused_and_a_null_one_is_skipped() {
    let said = compile("cam", &hooks(&[("on_read", &["http://x/a"]), ("runOnRead", &["http://x/b"])])).unwrap_err();
    assert!(said.to_string().contains("twice"));
    assert!(compile("cam", &hooks(&[("on_read", &[])])).unwrap().is_empty());
    assert!(compile("cam", &hooks(&[("on_nothing", &["http://x"])])).is_err());
}

#[test]
fn a_bad_address_is_refused_under_the_hooks_key_without_quoting_it() {
    let error = compile("cam", &hooks(&[("on_read", &["http://user:SECRETPASS@h/x"])])).unwrap_err();
    assert_eq!(error.key, "streams.cam.on_read");
    assert!(!error.to_string().contains("SECRETPASS"));
}
