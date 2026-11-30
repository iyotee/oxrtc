//! The `Host` and `If-None-Match` of a request for a page of the web
//! interface (D50): its Content-Security-Policy and its cache tag.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::web_headers(data) {
        panic!("{broken}");
    }
});
