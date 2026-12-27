//! Any bytes as a segment's `mtxi` box and as the start of a segment file: what
//! is read is in the bytes, and a box written is found again.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_recstore::fuzzing::recstore_mtxi(data) {
        panic!("{broken}");
    }
});
