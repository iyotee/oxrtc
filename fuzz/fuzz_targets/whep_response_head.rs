//! What a WHEP server answers an offer with: status, type, Location, ETag, body (F29 WH2).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::whep_response_head(data) {
        panic!("{broken}");
    }
});
