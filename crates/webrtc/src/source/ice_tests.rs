#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;

fn refused(text: &str) -> String {
    let SpecError::Invalid(reason) = parse_ice_servers(text).unwrap_err() else { panic!("not Invalid: {text}") };
    reason
}

#[test]
fn a_list_of_servers_as_a_browser_writes_it() {
    let servers = parse_ice_servers(
        r#"[{"urls":["stun:stun.example.net:3478"]},{"urls":"turn:turn.example.net","username":"u","credential":"c"}]"#,
    )
    .unwrap();
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0].urls, vec!["stun:stun.example.net:3478"]);
    assert!(servers[0].credential.is_none());
    assert_eq!(servers[1].username.as_deref(), Some("u"));
    assert_eq!(servers[1].credential.as_ref().map(oxrtc_core::Secret::expose), Some("c"));
}

#[test]
fn one_server_alone_is_a_list_of_one() {
    assert_eq!(parse_ice_servers(r#"{"urls":"stuns:s.example.net"}"#).unwrap().len(), 1);
}

#[test]
fn a_credential_is_never_in_what_is_printed() {
    let servers = parse_ice_servers(r#"[{"urls":"turn:t","username":"alice","credential":"hunter2hunter2"}]"#).unwrap();
    assert!(!format!("{servers:?}").contains("hunter2"));
}

#[test]
fn what_is_not_a_server_list_is_refused_without_quoting_it() {
    for bad in ["", "not json", "3", "\"stun:x\"", "[]", "[1]", "[{}]", r#"[{"urls":[]}]"#, r#"[{"urls":7}]"#] {
        let reason = refused(bad);
        assert!(reason.starts_with("#ice_servers"), "{bad}: {reason}");
        assert!(bad.is_empty() || !reason.contains(bad), "the reason quotes the value: {reason}");
    }
}

#[test]
fn a_url_of_another_scheme_is_refused() {
    for bad in ["http://x", "stun:", "turn", "stun:a b", "stun:a\u{7}b", "file:///etc/passwd"] {
        let text = serde_json::json!([{ "urls": [bad] }]).to_string();
        assert!(parse_ice_servers(&text).is_err(), "{bad}");
    }
}

#[test]
fn a_user_name_and_a_credential_come_together() {
    refused(r#"[{"urls":"turn:t","username":"u"}]"#);
    refused(r#"[{"urls":"turn:t","credential":"c"}]"#);
}

#[test]
fn every_bound_is_held() {
    let many =
        serde_json::json!((0..=MAX_ICE_SERVERS).map(|_| serde_json::json!({"urls": "stun:s"})).collect::<Vec<_>>());
    refused(&many.to_string());
    let urls = serde_json::json!([{ "urls": vec!["stun:s"; MAX_ICE_URLS + 1] }]);
    refused(&urls.to_string());
    let long = serde_json::json!([{ "urls": format!("stun:{}", "a".repeat(MAX_ICE_URL_BYTES)) }]);
    refused(&long.to_string());
    let user = serde_json::json!([{ "urls": "turn:t", "username": "u".repeat(MAX_ICE_USERNAME_BYTES + 1), "credential": "c" }]);
    refused(&user.to_string());
    let credential = serde_json::json!([{ "urls": "turn:t", "username": "u", "credential": "c".repeat(MAX_ICE_CREDENTIAL_BYTES + 1) }]);
    refused(&credential.to_string());
    refused(&"[".repeat(5000));
}
