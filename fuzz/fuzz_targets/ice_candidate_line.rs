//! The peer's candidate lines through the admission rule of a pulled session
//! (F29 WP3), against any signalling address.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::ice_candidate_line(data) {
        panic!("{broken}");
    }
});
