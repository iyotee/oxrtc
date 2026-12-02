//! A WHEP offer, the one SDP a remote browser writes entirely: read by the
//! same code `POST /api/webrtc` runs before any session exists, with its
//! microphone line and the lines it refuses.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::whep_offer(data) {
        panic!("{broken}");
    }
});
