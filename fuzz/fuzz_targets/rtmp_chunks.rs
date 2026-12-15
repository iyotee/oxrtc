//! Any bytes as an RTMP chunk stream (within the budget, the same messages
//! whatever the reads), and messages made from the bytes written and read back.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtmp::fuzzing::chunk_bytes(data) {
        panic!("{broken}");
    }
});
