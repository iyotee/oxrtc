//! Any bytes as the HTTP head that opens an RTSP tunnel, request and response:
//! one verdict whatever the reads, bounded, and the upgrade and QuickTime
//! readers on it.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtsp_tunnel::fuzzing::head(data) {
        panic!("{broken}");
    }
});
