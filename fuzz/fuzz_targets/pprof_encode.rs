//! The pprof encoder of `oxrtc-diag` (F21D1): any table of span paths, busy
//! times and counts, including the edge of a `u64`, encoded and read back
//! by a structural checker written apart from the encoder.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_diag::fuzzing::pprof_encode(data) {
        panic!("{broken}");
    }
});
