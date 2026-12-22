//! An entry of `webrtc.candidates`: an address, a name, `stun:port` or nothing.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::candidate_text(data) {
        panic!("{broken}");
    }
});
