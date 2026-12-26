//! Any bytes as an `Authorization` header (and as a WS-Security header)
//! through the ONVIF device's Digest and Basic verifiers: the bounds hold, no
//! panic, and nothing verifies against a password it was not made with.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_onvif_server::fuzzing::onvif_auth_header(data) {
        panic!("{broken}");
    }
});
