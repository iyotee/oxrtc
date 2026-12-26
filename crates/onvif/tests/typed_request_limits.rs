//! What a hostile client can make a device-side parser allocate (F18 OVA3
//! review): a request is read from a peer that is not trusted, so no list in
//! it grows with the document.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::body_of;
use oxrtc_onvif::media2::{GetProfiles, ProfilesRequest};
use oxrtc_onvif::op::{Operation, request_envelope};
use oxrtc_onvif::soap::Version;
use oxrtc_onvif::value::MAX_ENTRIES;

#[test]
fn a_profiles_request_with_tens_of_thousands_of_type_words_is_cut() {
    // One `Type` element is an `xs:list`: nine thousand words fit in one text run.
    let req = ProfilesRequest { token: None, types: vec![vec!["All"; 9_000].join(" ")] };
    let text = request_envelope::<GetProfiles>(Version::V12, &req);
    let got = GetProfiles::parse_request(&body_of(&text)).unwrap();
    assert_eq!(got.types.len(), MAX_ENTRIES);
}
