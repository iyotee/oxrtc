//! Any bytes through the constructors of the codec parameters and through
//! the codec name parser: nothing panics, an accepted parameter set validates
//! and fits its codec, a name that parses names a codec that parses back.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_codec::fuzzing::params_bytes(data) {
        panic!("{broken}");
    }
});
