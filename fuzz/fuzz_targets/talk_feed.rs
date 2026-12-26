//! A line's sound as a script of frames (any codec, size, timestamp step,
//! duplicate, reorder and wait) from one input format to one speaker format:
//! no panic, the speaker's clock never goes back, the memory bounded, every
//! frame and every packet accounted for.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_talk::fuzzing::feed_bytes(data) {
        panic!("{broken}");
    }
});
