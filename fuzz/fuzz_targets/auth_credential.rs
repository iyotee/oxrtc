//! A user's `pass:` line and a password to check it with (F20A2): read with
//! small bounds, never quoted back, verified without a panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_auth::fuzzing::credential(data) {
        panic!("{broken}");
    }
});
