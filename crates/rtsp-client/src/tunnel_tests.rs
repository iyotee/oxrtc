// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use super::*;

fn target(host: &str, port: u16, tls: bool) -> TunnelTarget {
    TunnelTarget {
        kind: Kind::Http,
        tls,
        host: host.into(),
        port,
        target: "/p?token=secret".into(),
        creds: Some(Credentials { username: "admin".into(), password: "hunter2".into() }),
    }
}

#[test]
fn the_host_header_leaves_out_only_the_ports_of_http() {
    assert_eq!(target("cam", 80, false).host_header(), "cam");
    assert_eq!(target("cam", 443, true).host_header(), "cam");
    assert_eq!(target("cam", 443, false).host_header(), "cam:443");
    assert_eq!(target("cam", 80, true).host_header(), "cam:80");
    assert_eq!(target("cam", 554, false).host_header(), "cam:554");
    assert_eq!(target("::1", 8554, false).host_header(), "[::1]:8554");
    assert_eq!(target("::1", 80, false).host_header(), "[::1]");
}

#[test]
fn a_tunnel_is_never_printed_with_its_credentials_or_its_target() {
    let shown = format!("{:?}", target("cam", 80, false));
    for secret in ["hunter2", "admin", "token", "secret"] {
        assert!(!shown.contains(secret), "{shown}");
    }
}

#[test]
fn a_refusal_says_that_a_redirect_is_not_followed() {
    let (head, _) =
        parse_head(b"HTTP/1.1 302 Found\r\nLocation: http://elsewhere/\r\n\r\n", Expect::Response).unwrap().unwrap();
    assert!(refusal(&head, "the server answered 302").ends_with("(a redirect is not followed)"));
    let (head, _) = parse_head(b"HTTP/1.1 403 Forbidden\r\n\r\n", Expect::Response).unwrap().unwrap();
    assert_eq!(refusal(&head, "the server answered 403"), "the server answered 403");
}
