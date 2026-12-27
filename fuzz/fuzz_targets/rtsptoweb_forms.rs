//! A request of the RTSPtoWeb family (HASSHM1): a path of `/stream/...`, then
//! a line end, then a body, through the readers of ids, channels, JSON stream
//! definitions and base64 offers.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::rtsptoweb_request(data) {
        panic!("{broken}");
    }
});
