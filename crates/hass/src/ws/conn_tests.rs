use serde_json::json;

use super::*;

fn one(text: &str) -> Frame {
    let mut frames = parse_frames(text).unwrap();
    assert_eq!(frames.len(), 1);
    frames.remove(0)
}

#[test]
fn the_auth_exchange_frames() {
    assert_eq!(one(r#"{"type":"auth_required","ha_version":"2026.11.3"}"#), Frame::AuthRequired);
    assert_eq!(
        one(r#"{"type":"auth_ok","ha_version":"2026.11.3"}"#),
        Frame::AuthOk { version: Some("2026.11.3".into()) }
    );
    assert_eq!(
        one(r#"{"type":"auth_invalid","message":"Invalid access token or password"}"#),
        Frame::AuthInvalid { message: "Invalid access token or password".into() }
    );
    let auth: Value = serde_json::from_str(&auth_message(&Secret::new("tok\"en"))).unwrap();
    assert_eq!(auth, json!({"type":"auth","access_token":"tok\"en"}));
}

#[test]
fn results_events_and_pings() {
    assert_eq!(
        one(r#"{"id":3,"type":"result","success":true,"result":{"frontend_stream_types":["hls","web_rtc"]}}"#),
        Frame::Result { id: 3, outcome: Ok(json!({"frontend_stream_types":["hls","web_rtc"]})) }
    );
    assert_eq!(
        one(r#"{"id":4,"type":"result","success":false,"error":{"code":"not_found","message":"Entity not found"}}"#),
        Frame::Result {
            id: 4,
            outcome: Err(CommandError { code: "not_found".into(), message: "Entity not found".into() })
        }
    );
    assert_eq!(one(r#"{"id":5,"type":"event","event":{"a":{}}}"#), Frame::Event { id: 5, event: json!({"a":{}}) });
    assert_eq!(one(r#"{"id":6,"type":"pong"}"#), Frame::Pong { id: 6 });
    assert_eq!(one(r#"{"id":7,"type":"ping"}"#), Frame::Ping { id: 7 });
    let sent: Value =
        serde_json::from_str(&command(9, "camera/capabilities", json!({"entity_id":"camera.x"}))).unwrap();
    assert_eq!(sent, json!({"id":9,"type":"camera/capabilities","entity_id":"camera.x"}));
}

#[test]
fn a_batch_is_read_and_a_huge_one_refused() {
    let frames = parse_frames(r#"[{"id":1,"type":"pong"},{"id":2,"type":"pong"}]"#).unwrap();
    assert_eq!(frames, vec![Frame::Pong { id: 1 }, Frame::Pong { id: 2 }]);
    let big = format!("[{}]", vec![r#"{"id":1,"type":"pong"}"#; MAX_BATCH + 1].join(","));
    assert!(parse_frames(&big).is_err());
}

#[test]
fn what_is_not_a_message_is_refused_never_a_panic() {
    for bad in [
        "",
        "null",
        "42",
        "\"x\"",
        "[1]",
        "{}",
        r#"{"type":5}"#,
        r#"{"type":"result"}"#,
        r#"{"id":"a","type":"pong"}"#,
        r#"{"id":1,"type":"result"}"#,
        r#"{"id":1,"type":"nope"}"#,
        "{\"type\":",
    ] {
        assert!(parse_frames(bad).is_err(), "{bad:?}");
    }
    // Deeper than serde_json's limit: refused, not a stack overflow.
    let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
    assert!(parse_frames(&deep).is_err());
}

#[test]
fn a_failed_command_maps_not_found_apart() {
    let e: HassError = CommandError { code: "not_found".into(), message: "m".into() }.into();
    assert!(matches!(e, HassError::NotFound(_)));
    let e: HassError = CommandError { code: "unknown_command".into(), message: "m".into() }.into();
    assert!(matches!(e, HassError::Command { .. }));
}
