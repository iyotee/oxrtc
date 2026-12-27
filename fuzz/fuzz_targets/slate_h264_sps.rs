//! A camera's SPS through the slate's reader and writers.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_slate::fuzzing::slate_h264_sps(data) {
        panic!("{broken}");
    }
});
