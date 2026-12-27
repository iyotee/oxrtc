//! A JWKS document and an OpenID discovery document (F20X3): bytes read as
//! either, from an open source and from a trusted one. Never a panic, never a
//! shared secret from an open source, never a key past the bounds, never a
//! `jwks_uri` off the issuer's origin.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_auth::fuzzing::jwks_doc(data) {
        panic!("{broken}");
    }
});
