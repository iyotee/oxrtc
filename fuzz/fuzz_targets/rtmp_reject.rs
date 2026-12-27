//! Any text as the description of a rejected RTMP `connect` (CLI2): reading it
//! never panics, every value read is bounded printable ASCII, and the answer
//! built from it is one query that never holds the password and never breaks
//! out of the application it is appended to.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Err(broken) = oxrtc_rtmp::fuzzing::rejection_invariants(text) {
        panic!("{broken}");
    }
});
