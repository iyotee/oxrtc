//! What a hostile HLS origin can say: a response head and its framing, a
//! `Content-Range`, `Set-Cookie` lines. Cut at the chosen read size and in one
//! piece: the byte caps hold, the jar stays small, the body is the same.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_http_client::fuzzing::hls_http_head_bytes(data) {
        panic!("{broken}");
    }
});
