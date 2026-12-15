//! A JSON Web Token (F20X2): bytes read as a token against a fixed key set,
//! and a valid token with one byte changed. Never a panic, never an
//! acceptance, bounded work.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_auth::fuzzing::jwt_token(data) {
        panic!("{broken}");
    }
});
