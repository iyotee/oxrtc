//! The `Link` header lines of a WHEP answer, read for ICE servers (F29 WH2).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::whep_link(data) {
        panic!("{broken}");
    }
});
