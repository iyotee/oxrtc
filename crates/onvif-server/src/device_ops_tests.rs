#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

#[test]
fn a_host_is_valid_only_in_the_forms_a_host_header_takes() {
    for ok in
        ["cam", "cam.lan", "cam.lan:8080", "192.168.1.2", "192.168.1.2:1984", "[::1]", "[fe80::1%eth0]:1984", "a_b-c.d"]
    {
        assert!(valid_host(ok), "{ok}");
    }
    for bad in [
        "",
        ":80",
        "cam:",
        "cam:123456",
        "cam:80x",
        "a b",
        "a/b",
        "a\"b",
        "<a>",
        "a&b",
        "cam:80:90",
        "[::1",
        "[::1]x",
        "[::1]:",
        "é.lan",
        "cam\r\nX: y",
    ] {
        assert!(!valid_host(bad), "{bad:?}");
    }
    assert!(valid_host(&"a".repeat(255)));
    assert!(!valid_host(&"a".repeat(256)));
}

#[test]
fn a_scope_is_percent_encoded_outside_a_small_alphabet() {
    assert_eq!(scope_text("front door"), "front%20door");
    assert_eq!(scope_text("a<b>&\"c"), "a%3Cb%3E%26%22c");
    assert_eq!(scope_text("ok-1_2.3"), "ok-1_2.3");
    assert_eq!(scope_text("é"), "%C3%A9");
}

#[test]
fn a_derived_serial_follows_its_seed_and_is_twelve_hex_digits() {
    let s = derived_serial("host\0/etc/oxrtc.yaml");
    assert_eq!(s, derived_serial("host\0/etc/oxrtc.yaml"));
    assert_ne!(s, derived_serial("host\0/other.yaml"));
    assert_eq!(s.len(), 12);
    assert!(s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase()));
}

#[test]
fn the_endpoint_uuid_follows_the_serial_and_has_the_shape_of_one() {
    let a = uuid_urn("SN-1");
    assert_eq!(a, uuid_urn("SN-1"));
    assert_ne!(a, uuid_urn("SN-2"));
    let tail = a.strip_prefix("urn:uuid:").unwrap();
    let parts: Vec<_> = tail.split('-').collect();
    assert_eq!(parts.iter().map(|p| p.len()).collect::<Vec<_>>(), [8, 4, 4, 4, 12]);
    assert!(parts[2].starts_with('5'), "version 5: {tail}");
    assert!(matches!(parts[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'), "variant: {tail}");
    assert!(tail.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit()));
}
