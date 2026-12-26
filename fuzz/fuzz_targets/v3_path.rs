//! The identifier and the path name a `/v3` route reads (F21C3): `uuid.Parse`'s
//! forms and words, a name that takes slashes.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::v3_path(data) {
        panic!("{broken}");
    }
});
