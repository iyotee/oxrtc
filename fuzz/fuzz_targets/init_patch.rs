//! An init segment patched as `stream.mp4?rotate=&scale=` patches it (D69).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_mp4::fuzzing::init_patch(data) {
        panic!("{broken}");
    }
});
