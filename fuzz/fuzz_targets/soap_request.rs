//! Any bytes as a request to the ONVIF device (method, content type,
//! `Authorization` and `Host` chosen by the first bytes; the rest the body)
//! through the service core, open and with a credential: no panic, and the
//! answer is bounded.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_onvif_server::fuzzing::soap_request(data) {
        panic!("{broken}");
    }
});
