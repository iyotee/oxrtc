//! Any bytes as a WS-Security header (and as a date and a POSIX time zone)
//! through the ONVIF crate's token parser and verifier: bounds hold, no panic,
//! a digest never verifies against a password it was not made with.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_onvif::fuzzing::wsse_token(data) {
        panic!("{broken}");
    }
});
