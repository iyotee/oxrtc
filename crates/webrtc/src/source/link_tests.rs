#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;

fn one(value: &str) -> Vec<IceServer> {
    ice_servers([value])
}

#[test]
fn a_stun_server_with_no_credential_is_read() {
    let servers = one(r#"<stun:stun.example.org:3478>; rel="ice-server""#);
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].urls, ["stun:stun.example.org:3478"]);
    assert_eq!(servers[0].username, None);
    assert!(servers[0].credential.is_none());
}

#[test]
fn a_turn_server_carries_its_username_and_password_in_any_order() {
    let in_mediamtx_order = one(
        r#"<turn:t.example:3478?transport=udp>; rel="ice-server"; username="user"; credential="pa:ss"; credential-type="password""#,
    );
    let shuffled = one(
        r#"<turn:t.example:3478?transport=udp>; credential-type=password; credential="pa:ss"; rel=ice-server; username=user"#,
    );
    for servers in [in_mediamtx_order, shuffled] {
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].urls, ["turn:t.example:3478?transport=udp"]);
        assert_eq!(servers[0].username.as_deref(), Some("user"));
        assert_eq!(servers[0].credential.as_ref().map(Secret::expose), Some("pa:ss"));
    }
}

#[test]
fn a_quoted_credential_keeps_its_escapes_commas_semicolons_and_angle_brackets() {
    let servers = one(
        r#"<turn:t.example>; rel="ice-server"; username="a,b;c"; credential="q\"uo\\te<>x"; credential-type="password""#,
    );
    assert_eq!(servers.len(), 1, "{servers:?}");
    assert_eq!(servers[0].username.as_deref(), Some("a,b;c"));
    assert_eq!(servers[0].credential.as_ref().map(Secret::expose), Some(r#"q"uo\te<>x"#));
}

#[test]
fn several_links_share_a_line_and_several_lines_add_up() {
    let servers = ice_servers([
        r#"<stun:a.example>; rel="ice-server", <turn:b.example>; rel="ice-server"; username="u"; credential="p""#,
        r#"<stun:c.example>; rel="ice-server""#,
    ]);
    let urls: Vec<&str> = servers.iter().map(|s| s.urls[0].as_str()).collect();
    assert_eq!(urls, ["stun:a.example", "turn:b.example", "stun:c.example"]);
}

#[test]
fn a_link_that_is_not_an_ice_server_or_not_one_we_can_use_is_skipped_without_failing_the_rest() {
    let servers = ice_servers([
        r#"<https://example.org/next>; rel="next""#,
        r#"<https://example.org/a>; rel="ice-server""#,
        r#"<turn:o.example>; rel="ice-server"; username="u"; credential="token"; credential-type="oauth""#,
        "not a link at all",
        "<stun:no-end; rel=\"ice-server\"",
        r#"<stun:kept.example>; rel="preload ice-server""#,
        r#"<>; rel="ice-server""#,
        r#"<stun:>; rel="ice-server""#,
    ]);
    let urls: Vec<&str> = servers.iter().map(|s| s.urls[0].as_str()).collect();
    assert_eq!(urls, ["stun:kept.example"]);
}

#[test]
fn the_scheme_and_the_relation_are_matched_without_regard_to_case() {
    let servers = one(r#"<TURNS:t.example:5349>; REL="Ice-Server"; USERNAME="u"; Credential="p""#);
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].username.as_deref(), Some("u"));
}

#[test]
fn an_answer_adds_at_most_eight_servers_and_reads_at_most_the_bound_of_a_line() {
    let many: Vec<String> = (0..40).map(|i| format!(r#"<stun:s{i}.example>; rel="ice-server""#)).collect();
    assert_eq!(ice_servers(many.iter().map(String::as_str)).len(), MAX_ICE_SERVERS);
    let one_line = many.join(", ");
    assert_eq!(ice_servers([one_line.as_str()]).len(), MAX_ICE_SERVERS);
    let padded = format!("{}<stun:late.example>; rel=\"ice-server\"", " ".repeat(MAX_LINK_BYTES));
    assert!(ice_servers([padded.as_str()]).is_empty(), "past the bound of a line nothing is read");
    let long_url = format!("<stun:{}>; rel=\"ice-server\"", "a".repeat(MAX_URL_BYTES));
    assert!(one(&long_url).is_empty());
}

#[test]
fn a_credential_never_shows_in_the_debug_of_a_server() {
    let servers = one(r#"<turn:t.example>; rel="ice-server"; username="u"; credential="hunter2""#);
    assert!(!format!("{servers:?}").contains("hunter2"));
}

proptest! {
    #[test]
    fn no_text_makes_the_reader_panic_or_exceed_its_bounds(text in "\\PC{0,400}") {
        prop_assert!(ice_servers([text.as_str()]).len() <= MAX_ICE_SERVERS);
    }

    #[test]
    fn text_shaped_like_links_never_breaks_a_bound(text in "(<[a-z:.0-9?=]{0,30}>|; rel=\"ice-server\"|; username=\"[a-z\\\\\"]{0,6}\"|; credential=[a-z\"]{0,5}|, |;|\"){0,60}") {
        for server in ice_servers([text.as_str()]) {
            prop_assert!(server.urls.iter().all(|u| u.len() <= MAX_URL_BYTES));
        }
    }
}
