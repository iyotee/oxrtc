//! An NVR answers for every channel it records (F18 OVA3 review): the answer
//! is big and is still read, cut to the bounds of the typed lists, and says
//! it was cut.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use common::full_profile;
use oxrtc_onvif::media::{self, GetProfiles, ProfileList};
use oxrtc_onvif::op::{Operation, response_envelope};
use oxrtc_onvif::soap::{Envelope, Version};
use oxrtc_onvif::value::MAX_PROFILES;
use oxrtc_onvif::xml::Limits;

#[test]
fn an_nvr_answering_with_hundreds_of_full_profiles_is_read_and_cut() {
    // 64 channels with a main, a sub and a third stream is 192 profiles, and the
    // module says a device serves up to 256. Each full profile is about sixty
    // elements here (more on a camera with PTZ and analytics): 400 of them are
    // 850 KB and 24,000 elements, inside the 1 MiB and 100,000 events the reader
    // allows. The old node bound of 16,384 refused the answer whole at 300.
    for count in [192usize, 256, 400] {
        let profiles: Vec<_> = (0..count).map(|i| full_profile(&format!("p{i}"))).collect();
        let list = ProfileList { profiles, truncated: false };
        let text = response_envelope::<GetProfiles>(Version::V12, &list);
        assert!(text.len() < Limits::DEFAULT.max_bytes, "{count}: {} bytes", text.len());
        let envelope = Envelope::parse(text.as_bytes(), Limits::DEFAULT).unwrap_or_else(|e| panic!("{count}: {e}"));
        let read = media::GetProfiles::parse_response(&envelope.body).unwrap();
        assert_eq!(read.profiles.len(), MAX_PROFILES, "{count}");
        assert!(read.truncated, "{count}");
    }
}
