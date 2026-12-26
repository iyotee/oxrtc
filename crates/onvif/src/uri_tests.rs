#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]
use super::*;

#[test]
fn a_uri_is_cut_at_its_authority() {
    let p = split("rtsp://admin:p%40ss@10.0.0.7:554/live/ch0?x=1#f").unwrap();
    assert_eq!(
        (p.scheme, p.userinfo, p.host, p.port, p.rest),
        ("rtsp", Some("admin:p%40ss"), "10.0.0.7", Some("554"), "/live/ch0?x=1#f")
    );
    let p = split("http://[fe80::1]:8080/onvif").unwrap();
    assert_eq!((p.host, p.port, p.rest), ("fe80::1", Some("8080"), "/onvif"));
    let p = split("http://cam").unwrap();
    assert_eq!((p.host, p.port, p.rest), ("cam", None, ""));
    assert!(split("not a uri").is_none());
    assert!(split("http://").is_none());
    assert!(split("://h/").is_none());
}

#[test]
fn the_host_is_replaced_and_everything_else_kept() {
    assert_eq!(
        with_host("http://0.0.0.0:8899/onvif/device_service", "192.168.1.9"),
        "http://192.168.1.9:8899/onvif/device_service"
    );
    assert_eq!(with_host("rtsp://u:p@10.0.0.7/a?b=1", "cam.example"), "rtsp://u:p@cam.example/a?b=1");
    assert_eq!(with_host("http://10.0.0.7:80/x", "fe80::2"), "http://[fe80::2]:80/x");
    assert_eq!(with_host("garbage", "h"), "garbage");
}

#[test]
fn unreachable_and_private_hosts_are_told_apart() {
    for h in ["0.0.0.0", "127.0.0.1", "::", "::1", "localhost", "LOCALHOST"] {
        assert!(is_unreachable_host(h), "{h}");
    }
    for h in ["192.168.1.9", "cam.example", "8.8.8.8"] {
        assert!(!is_unreachable_host(h), "{h}");
    }
    assert!(is_private_host("192.168.1.9"));
    assert!(is_private_host("10.1.2.3"));
    assert!(is_private_host("169.254.3.4"));
    assert!(!is_private_host("8.8.8.8"));
    assert_eq!(host_of("rtsp://a:b@h:1/x"), Some("h"));
}

#[test]
fn every_spelling_of_this_machine_is_unreachable() {
    // The C library's resolver reads all of these as an address of this machine
    // (inet_aton: fewer than four parts, octal, hexadecimal, one 32-bit number)
    // and an IPv4-mapped IPv6 literal reaches the IPv4 address it wraps; a
    // camera that announces one is asking this server to call itself.
    for h in [
        "::ffff:127.0.0.1",
        "::ffff:0.0.0.0",
        "[::1]",
        "127.1",
        "127.0.1",
        "0x7f.0.0.1",
        "0x7f000001",
        "2130706433",
        "017700000001",
        "0177.0.0.1",
        "127.255.255.254",
        "0",
        "0.1.2.3",
        "localhost.",
        "LocalHost.",
        "api.localhost",
        "a.b.localhost.",
    ] {
        assert!(is_unreachable_host(h), "{h}");
    }
    for h in ["::ffff:192.168.1.9", "128.0.0.1", "126.255.255.255", "notlocalhost", "localhost.example", "fe80::1"] {
        assert!(!is_unreachable_host(h), "{h}");
    }
}
