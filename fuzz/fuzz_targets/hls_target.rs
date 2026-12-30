//! Which addresses an HLS playlist may send a request to: a loopback or
//! metadata spelling is never public, every form of an IPv4 address keeps its
//! class, and the policy's decisions are consistent (D238).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_http_client::fuzzing::hls_target_bytes(data) {
        panic!("{broken}");
    }
});
