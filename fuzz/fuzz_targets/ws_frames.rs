//! Any bytes into the WebSocket frame decoder of the RTSP tunnel, whole and
//! cut into reads, then written as frames and read back: the same data, bounded
//! memory.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtsp_tunnel::fuzzing::frames(data) {
        panic!("{broken}");
    }
});
