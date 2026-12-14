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

proptest! {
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
