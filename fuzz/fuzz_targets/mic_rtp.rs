//! The packets of a page's microphone as a script: any codec, size, spacing
//! and clock, through the checks that bound what this server carries to a
//! speaker.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::mic_rtp(data) {
        panic!("{broken}");
    }
});
