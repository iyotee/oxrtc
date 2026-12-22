//! A vendor cloud's `Set-Cookie` answer: parsed, stored and replayed by the
//! REST helper's jar, never crossing to a host RFC 6265 would not send it to.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rest::fuzzing::set_cookie_bytes(data) {
        panic!("{broken}");
    }
});
