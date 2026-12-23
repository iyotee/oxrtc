//! The stream address a camera answers, for every host policy of an
//! `onvif://` source: an allowed scheme, the host the policy allows, only
//! the user's credential, and nothing secret in the redacted form.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_onvif_client::fuzzing::stream_uri(data) {
        panic!("{broken}");
    }
});
