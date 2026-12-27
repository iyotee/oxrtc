//! A Creality printer's answer, as an envelope and an SDP to repair (F29 WH3).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::creality_envelope(data) {
        panic!("{broken}");
    }
});
