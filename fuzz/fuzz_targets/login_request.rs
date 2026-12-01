//! A request's `Cookie` header and a login's body (D58): the session cookies
//! read from it and the credential read from the body.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::login_request(data) {
        panic!("{broken}");
    }
});
