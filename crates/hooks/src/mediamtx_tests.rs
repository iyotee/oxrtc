use std::collections::HashSet;

use crate::kind::EventKind;
use crate::mediamtx::{CONNECTION_KINDS, HOOKS, READER_TYPES, Role, Scope, by_hook, by_kind, type_string};

const OBSERVE_KINDS: &[&str] = &["rtsp", "rtsps", "rtmp", "rtmps", "srt", "webrtc", "hls_session", "moq"];

#[test]
fn there_are_thirteen_hooks_each_with_its_own_key_and_its_own_event() {
    assert_eq!(HOOKS.len(), 13);
    let keys: HashSet<_> = HOOKS.iter().map(|r| r.hook).collect();
    let kinds: HashSet<_> = HOOKS.iter().map(|r| r.kind.name()).collect();
    assert_eq!((keys.len(), kinds.len()), (13, 13));
}

#[test]
fn the_deprecated_spellings_find_the_same_row_as_the_current_ones() {
    assert_eq!(by_hook("runOnReady"), by_hook("runOnAvailable"));
    assert_eq!(by_hook("runOnNotReady"), by_hook("runOnUnavailable"));
    assert!(by_hook("runOnReady").is_some());
    assert_eq!(by_hook("runonread"), None, "MediaMTX's keys are case-sensitive");
    assert_eq!(by_hook("runOnReadRestart"), None, "a Restart flag is not a hook");
}

#[test]
fn a_row_is_found_by_its_kind_and_a_kind_without_a_hook_has_none() {
    for row in HOOKS {
        assert_eq!(by_kind(row.kind).map(|r| r.hook), Some(row.hook));
    }
    assert!(by_kind(EventKind::ServerStarted).is_none());
    assert!(by_kind(EventKind::AuthFailed).is_none());
}

#[test]
fn only_connect_and_disconnect_are_global_and_have_no_path() {
    for row in HOOKS {
        let global = row.scope == Scope::Global;
        assert_eq!(global, matches!(row.hook, "runOnConnect" | "runOnDisconnect"), "{}", row.hook);
    }
}

#[test]
fn a_hook_and_its_pair_carry_the_same_variables() {
    for (a, b) in [
        ("runOnDemand", "runOnUnDemand"),
        ("runOnAvailable", "runOnUnavailable"),
        ("runOnOnline", "runOnOffline"),
        ("runOnRead", "runOnUnread"),
        ("runOnConnect", "runOnDisconnect"),
    ] {
        assert_eq!(by_hook(a).map(|r| r.variables), by_hook(b).map(|r| r.variables), "{a}/{b}");
    }
}

#[test]
fn the_query_is_escaped_once_as_mediamtx_does_and_only_where_it_has_one() {
    for row in HOOKS {
        let query = row.variables.iter().find(|v| v.name == "MTX_QUERY");
        let expected = matches!(
            row.hook,
            "runOnDemand"
                | "runOnUnDemand"
                | "runOnAvailable"
                | "runOnUnavailable"
                | "runOnOnline"
                | "runOnOffline"
                | "runOnRead"
                | "runOnUnread"
        );
        assert_eq!(query.is_some(), expected, "{}", row.hook);
        assert!(query.is_none_or(|v| v.query_escaped), "{}", row.hook);
    }
}

#[test]
fn every_type_string_is_one_mediamtx_names_and_none_is_invented() {
    let mut seen = HashSet::new();
    for kind in OBSERVE_KINDS {
        for role in [Role::Session, Role::Connection] {
            if let Some(text) = type_string(kind, role) {
                seen.insert(text);
                assert!(READER_TYPES.contains(&text), "{kind} {role:?} gives {text}, not a MediaMTX reader type");
            }
        }
    }
    // Every MediaMTX reader type is reachable from one of oxrtc's kinds.
    for text in READER_TYPES {
        assert!(seen.contains(text), "{text} unreachable");
    }
}

#[test]
fn rtsp_has_a_session_and_a_connection_and_rtmp_one_object_for_both() {
    assert_eq!(type_string("rtsp", Role::Session), Some("rtspSession"));
    assert_eq!(type_string("rtsp", Role::Connection), Some("rtspConn"));
    assert_eq!(type_string("rtsps", Role::Session), Some("rtspsSession"));
    assert_eq!(type_string("rtsps", Role::Connection), Some("rtspsConn"));
    assert_eq!(type_string("rtmp", Role::Session), type_string("rtmp", Role::Connection));
    assert_eq!(type_string("rtmps", Role::Session), Some("rtmpsConn"));
    assert_eq!(type_string("srt", Role::Session), Some("srtConn"));
    assert_eq!(type_string("webrtc", Role::Session), Some("webRTCSession"));
    assert_eq!(type_string("hls_session", Role::Session), Some("hlsSession"));
    assert_eq!(type_string("moq", Role::Session), Some("moqSession"));
    assert_eq!(type_string("ffmpeg", Role::Session), None);
    assert_eq!(type_string("", Role::Connection), None);
}

#[test]
fn hls_webrtc_and_moq_have_no_connection_as_in_mediamtx() {
    for kind in OBSERVE_KINDS {
        let has = type_string(kind, Role::Connection).is_some();
        assert_eq!(has, CONNECTION_KINDS.contains(kind), "{kind}");
    }
    assert!(!CONNECTION_KINDS.contains(&"hls_session"));
}
