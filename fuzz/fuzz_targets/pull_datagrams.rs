//! A script of what a peer does to an established pulled WebRTC session:
//! media carried well, dropped, corrupted or injected from nowhere, requests
//! for a picture, time passing.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::pull_datagrams(data) {
        panic!("{broken}");
    }
});
