//! `api.origin`'s and `api.frame_ancestors`' entries and a page's `Origin`
//! header (D59): the origins read, the frame policy written, a page let in.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::origins(data) {
        panic!("{broken}");
    }
});
