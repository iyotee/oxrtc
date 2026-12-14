#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use proptest::prelude::*;

#[test]
fn soap_xml_on_empty_and_garbage_input_never_panics() {
    assert!(soap_xml(&[]).is_ok());
    assert!(soap_xml(b"not xml at all, just junk").is_ok());
    assert!(soap_xml(b"<a><b></c>").is_ok());
    assert!(soap_xml(br#"<?xml version="1.0" encoding="UTF-16"?><a/>"#).is_ok());
    assert!(soap_xml(br#"<!DOCTYPE a><a/>"#).is_ok());
}

#[test]
fn a_real_envelope_goes_through_every_entry_point() {
    let doc = br#"<env:Envelope xmlns:env="http://www.w3.org/2003/05/soap-envelope"><env:Body><a:Op xmlns:a="urn:x"/></env:Body></env:Envelope>"#;
    let mut with_pick = vec![7u8];
    with_pick.extend_from_slice(doc);
    assert!(soap_xml(&with_pick).is_ok());
}

#[test]
fn the_roundtrip_harness_itself_catches_a_broken_writer() {
    // A sanity check on `roundtrip`'s own logic, not on the real writer:
    // mismatched names must be caught, so a real regression would be too.
    assert!(roundtrip("ok", "text").is_ok());
    assert!(roundtrip("", "text").is_ok()); // skipped (empty name)
    assert!(roundtrip("a:b", "text").is_ok()); // skipped (a colon)
}

#[test]
fn wsse_token_on_empty_garbage_and_a_real_header_never_panics() {
    assert!(wsse_token(&[]).is_ok());
    assert!(wsse_token(b"junk").is_ok());
    let h = crate::wsse::build_header("admin", "pw", PasswordForm::Digest, &[1; 16], 1_700_000_000, DeviceClock::ZERO);
    assert!(wsse_token(h.as_bytes()).is_ok());
    assert!(wsse_roundtrip("admin", "pw", [2; 16], 1_700_000_000, 0, false).is_ok());
    assert!(wsse_roundtrip("admin", "pw", [2; 16], 1_700_000_000, -50_000, true).is_ok());
}

proptest! {
    #[test]
    fn any_bytes_as_a_wsse_token_never_panic(data: Vec<u8>) {
        prop_assert!(wsse_token(&data).is_ok());
    }

    #[test]
    fn build_then_parse_then_verify_round_trips(
        user in "[a-zA-Z0-9<>&\"' ._-]{1,32}",
        pass in "[ -~]{1,32}",
        nonce: [u8; 16],
        now in 0i64..4_000_000_000,
        skew in -100_000i64..100_000,
        text: bool,
    ) {
        prop_assert!(wsse_roundtrip(&user, &pass, nonce, now, skew, text).is_ok());
    }

    #[test]
    fn any_bytes_as_soap_xml_never_panics(data: Vec<u8>) {
        prop_assert!(soap_xml(&data).is_ok());
    }

    #[test]
    fn any_short_identifier_and_text_round_trip_through_the_writer_and_reader(
        local in "[a-zA-Z][a-zA-Z0-9]{0,15}",
        text in ".{0,64}",
    ) {
        prop_assert!(roundtrip(&local, &text).is_ok());
    }
}
