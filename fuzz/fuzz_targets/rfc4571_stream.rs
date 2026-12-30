//! The RFC 4571 framing of ICE-TCP, both sides (F29 WP4): a stream cut by the
//! reads anywhere gives the same frames, and the buffer stays bounded.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    oxrtc_webrtc::fuzzing::rfc4571_stream(data);
});
