//! The fuzz target's harness on stable, under proptest.

use proptest::prelude::*;

use super::*;

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// A `Set-Cookie` line shaped like one a vendor's login answer sends:
/// `name=value` and zero or more attributes, some of which name the other
/// host so a run has a real chance of hitting the boundary this harness
/// checks.
fn line() -> impl Strategy<Value = String> {
    let attr = prop::sample::select(vec![
        "".to_owned(),
        "; Secure".to_owned(),
        "; HttpOnly".to_owned(),
        "; Path=/v1".to_owned(),
        "; Path=/other".to_owned(),
        "; Domain=a.example".to_owned(),
        "; Domain=example".to_owned(),
        "; Domain=evil.net".to_owned(),
        "; Max-Age=0".to_owned(),
        "; Max-Age=60".to_owned(),
        "; Expires=Fri, 01 Jan 2100 00:00:00 GMT".to_owned(),
        "; Expires=not-a-date".to_owned(),
    ]);
    ("[a-z]{1,8}", "[a-zA-Z0-9]{0,12}", prop::collection::vec(attr, 0..4))
        .prop_map(|(name, value, attrs): (String, String, Vec<String>)| format!("{name}={value}{}", attrs.concat()))
}

#[test]
fn a_plain_cookie_reaches_only_the_host_that_set_it() {
    assert_eq!(set_cookie("a.example", "/v1/login", "s=1", "a.example", "/v1/devices"), Ok(()));
    assert_eq!(
        set_cookie("a.example", "/v1/login", "s=1", "b.example", "/v1/devices"),
        Ok(()),
        "a plain cookie never crosses to another host, so none is sent"
    );
}

#[test]
fn a_domain_cookie_reaches_a_subdomain_but_the_harness_catches_a_wider_one() {
    assert_eq!(set_cookie("a.example", "/", "s=1; Domain=a.example", "sub.a.example", "/"), Ok(()));
}

#[test]
fn the_byte_entry_point_accepts_a_short_input_without_panicking() {
    assert_eq!(set_cookie_bytes(&[]), Ok(()));
    assert_eq!(set_cookie_bytes(&[0]), Ok(()));
    assert_eq!(set_cookie_bytes(b"\x00\x01s=1; Domain=a.example"), Ok(()));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Any two host indices and any shaped line: no panic, no crossing.
    #[test]
    fn plausible_lines_never_cross_a_host_boundary(
        setter in 0usize..5,
        reader in 0usize..5,
        line in line(),
    ) {
        let hosts = ["a.example", "b.example", "sub.a.example", "a.example.evil.net", "api.a.example"];
        prop_assert_eq!(set_cookie(hosts[setter], "/v1/login", &line, hosts[reader], "/v1/devices"), Ok(()));
    }

    /// The byte-driven entry point the fuzzer uses, on arbitrary bytes.
    #[test]
    fn fuzzer_entry(data in prop::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(set_cookie_bytes(&data), Ok(()));
    }
}
