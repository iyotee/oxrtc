//! Any bytes as the peer of an RTMP handshake, both ends: 3073 bytes read and
//! written at most, the same whatever the reads, and a digest this side wrote
//! verifies.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtmp::fuzzing::handshake_bytes(data) {
        panic!("{broken}");
    }
});
