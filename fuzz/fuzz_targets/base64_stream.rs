//! Any bytes into the base64 body of the HTTP tunnel, chunked and whole: the
//! same; the input encoded request by request comes back as it was.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtsp_tunnel::fuzzing::base64_body(data) {
        panic!("{broken}");
    }
});
