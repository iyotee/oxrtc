#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;
use crate::kind::EventKind;

fn hooks(items: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    items.iter().map(|(k, v)| ((*k).to_owned(), v.iter().map(|s| (*s).to_owned()).collect())).collect()
}

#[test]
fn a_hook_becomes_an_endpoint_that_receives_its_event_for_its_stream() {
    let out =
        compile("cam1", &hooks(&[("on_available", &["http://hass.lan:8123/api/webhook/cam1-up"])]), &mut Vec::new())
            .unwrap();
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
        let out = compile("cam", &hooks(&[(key, &["http://x/h"])]), &mut Vec::new()).unwrap();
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
    let out = compile("~^cam(\\d+)$", &hooks(&[("runOnRead", &[line])]), &mut Vec::new()).unwrap();
    assert_eq!(out[0].streams.select("cam9"), Some(vec!["9".to_owned()]));
}

#[test]
fn several_addresses_under_one_hook_are_several_endpoints() {
    let out = compile("cam", &hooks(&[("on_read", &["http://a/1", "http://b/2"])]), &mut Vec::new()).unwrap();
    assert_eq!(out.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["cam.runOnRead#1", "cam.runOnRead#2"]);
    let many: Vec<&str> = vec!["http://a/1"; MAX_URLS_PER_HOOK + 1];
    assert!(compile("cam", &hooks(&[("on_read", &many)]), &mut Vec::new()).is_err());
}

#[test]
fn a_command_is_refused_naming_the_key_and_at_most_its_first_word() {
    for (value, shown) in [
        ("ffmpeg -i rtsp://u:SECRETPASS@h/x -c copy out.mp4", Some("ffmpeg")),
        ("python3 notify.py $MTX_PATH", Some("python3")),
        ("curl -k http://x/y?t=TOKENVALUE", Some("curl")),
        ("hooks.slack.com/services/T000/B000/XXXXTOKEN", None),
        ("/usr/local/bin/notify --token TOKENVALUE", None),
        ("", None),
    ] {
        if value.is_empty() {
            continue;
        }
        let error = compile("cam1", &hooks(&[("runOnRead", &[value])]), &mut Vec::new()).unwrap_err();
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
        let said = compile("cam", &hooks(&[(key, &["http://x/h"])]), &mut Vec::new()).unwrap_err().to_string();
        assert!(said.contains("server-wide") && said.contains(event), "{said}");
    }
    for key in ["on_demand", "runOnUnDemand"] {
        let said = compile("cam", &hooks(&[(key, &["http://x/h"])]), &mut Vec::new()).unwrap_err().to_string();
        assert!(
            said.contains("gate hook") && said.contains("stream.demand") || said.contains("stream.undemand"),
            "{said}"
        );
    }
}

#[test]
fn a_hook_named_in_both_spellings_is_refused_and_a_null_one_is_skipped() {
    let said = compile("cam", &hooks(&[("on_read", &["http://x/a"]), ("runOnRead", &["http://x/b"])]), &mut Vec::new())
        .unwrap_err();
    assert!(said.to_string().contains("twice"));
    assert!(compile("cam", &hooks(&[("on_read", &[])]), &mut Vec::new()).unwrap().is_empty());
    assert!(compile("cam", &hooks(&[("on_nothing", &["http://x"])]), &mut Vec::new()).is_err());
}

#[test]
fn a_bad_address_is_refused_under_the_hooks_key_without_quoting_it() {
    let error = compile("cam", &hooks(&[("on_read", &["http://user:SECRETPASS@h/x"])]), &mut Vec::new()).unwrap_err();
    assert_eq!(error.key, "streams.cam.on_read");
    assert!(!error.to_string().contains("SECRETPASS"));
}

#[test]
fn the_notification_keys_are_every_hook_but_the_global_ones_and_the_gates() {
    let keys = notification_keys();
    assert_eq!(keys.len(), 11, "{keys:?}");
    for gate in ["on_demand", "on_undemand", "on_connect", "on_disconnect"] {
        assert!(!keys.contains(&gate), "{gate}");
    }
    for key in &keys {
        assert!(is_hook_key(key), "{key}");
    }
}

/// Fourteen lines of the kind MediaMTX's own file and its users' files carry
/// as `runOn*` values, pasted as they are: each is a rule or is refused naming
/// its key, never the arguments.
#[test]
fn fourteen_pasted_mediamtx_values_each_load_or_are_refused_with_the_text_of_the_decision() {
    let pasted: [(&str, &str, bool); 14] = [
        ("runOnRead", "http://hass.lan:8123/api/webhook/x?path=$MTX_PATH&type=$MTX_READER_TYPE", true),
        ("runOnUnread", "https://hooks.example.net/in/${MTX_PATH}", true),
        ("runOnAvailable", "http://n8n.lan/webhook/up?q=$MTX_QUERY", true),
        ("runOnUnavailable", "http://n8n.lan/webhook/down?src=$MTX_SOURCE_TYPE/$MTX_SOURCE_ID", true),
        ("runOnReady", "http://h/ready", true),
        ("runOnNotReady", "http://h/notready", true),
        ("runOnRecordSegmentComplete", "http://h/seg?f=$MTX_SEGMENT_PATH&d=$MTX_SEGMENT_DURATION", true),
        ("runOnRead", "curl -X POST http://x/$MTX_PATH -d TOKEN123", true),
        ("runOnRead", "curl -u admin:TOKEN123 http://x/$MTX_PATH", false),
        ("runOnRead", "sh -c 'echo $MTX_PATH >> /tmp/readers.log'", false),
        ("runOnUnread", "./notify.sh $MTX_PATH TOKEN123", false),
        ("runOnInit", "ffmpeg -i rtsp://127.0.0.1:$RTSP_PORT/$MTX_PATH -c copy -f rtsp rtsp://other/TOKEN123", false),
        ("runOnAvailable", "python3 /opt/hook.py --key TOKEN123", false),
        ("runOnRecordSegmentCreate", "/usr/bin/mv $MTX_SEGMENT_PATH /srv/TOKEN123", false),
    ];
    for (key, value, loads) in pasted {
        match compile("cam", &hooks(&[(key, &[value])]), &mut Vec::new()) {
            Ok(rules) => assert!(loads && rules.len() == 1 && rules[0].sugar, "{key}: {value}"),
            Err(e) => {
                assert!(!loads, "{key}: {value}: {e}");
                assert_eq!(e.key, format!("streams.cam.{key}"));
                assert!(e.reason.contains("command hooks are not built"), "{e}");
                assert!(!e.to_string().contains("TOKEN123"), "{e}");
            }
        }
    }
}
