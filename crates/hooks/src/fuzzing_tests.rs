//! The proptest twins of the fuzz targets of this crate: the same harness on
//! generated input, so that the invariants are held on every run of the tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use proptest::prelude::*;

use crate::fuzzing::{endpoints_hold, hook_template};

fn hostile() -> impl Strategy<Value = String> {
    prop_oneof![
        "\\PC{0,60}",
        Just("a\r\nX-Injected: 1".to_owned()),
        Just("evil.example/@host".to_owned()),
        Just("\"},{\"x\":\"".to_owned()),
        Just("a&b=c#d?e".to_owned()),
        Just("\u{85}\u{2028}\u{0}".to_owned()),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn any_bytes_hold_the_template_invariants(data in proptest::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(hook_template(&data), Ok(()));
    }

    #[test]
    fn a_template_with_hostile_values_holds_them(
        template in "(https?://[a-z.]{1,12}(:[0-9]{2,4})?/)?[a-z/?=&{}$|_A-Z0-9]{0,80}",
        a in hostile(), b in hostile(), c in hostile(),
    ) {
        let data = format!("{template}\0{a}\0{b}\0{c}");
        prop_assert_eq!(hook_template(data.as_bytes()), Ok(()));
    }
}

#[test]
fn the_seeds_hold() {
    for seed in [
        "http://h:81/p/{stream}?q={query}&e={error}\0a/../b\0x\r\ny\0\"",
        "http://h/{stream|raw}\0a",
        "{\"text\": \"{event} {stream}\"}\0a\"b\\\0c",
        "http://{stream}.example.net/\0evil",
        "$MTX_PATH ${MTX_QUERY} $G1\0\u{0}",
    ] {
        assert_eq!(hook_template(seed.as_bytes()), Ok(()), "{seed:?}");
    }
}

#[test]
fn a_parsed_section_holds_its_endpoints() {
    use crate::config::{Endpoint, RawEndpoint};
    let mut hooks = crate::section::HooksConfig::default();
    let raw = RawEndpoint { url: Some("https://h.example/hook?token=SECRET".into()), ..RawEndpoint::default() };
    hooks.endpoints.push(Endpoint::build("a", raw).unwrap());
    assert_eq!(endpoints_hold(&hooks), Ok(()));
}
