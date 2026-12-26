//! A publisher's offer (WHIP): the SDP a camera or a browser writes to send
//! its media, read by the same code `POST /api/webrtc?dst=` runs before any
//! session exists: its sending lines, the codecs this server receives on
//! them, the lines it refuses, and the answer made of the rest.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::whip_offer(data) {
        panic!("{broken}");
    }
});
