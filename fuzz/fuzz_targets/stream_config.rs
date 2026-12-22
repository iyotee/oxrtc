//! The body of `PUT` and `PATCH /api/v1/config/streams/{name}` (F21G3, D189):
//! read as an object, merged into a stream that has a password, refused with
//! a message that names a key and quotes no value.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::stream_config(data) {
        panic!("{broken}");
    }
});
