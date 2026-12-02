//! The `Transport` header of a `SETUP`: any bytes as its value. See
//! `oxrtc_rtsp_server::fuzzing::transport_header`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtsp_server::fuzzing::transport_header(data) {
        panic!("{broken}");
    }
});
