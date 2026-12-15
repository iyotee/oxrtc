//! Any bytes into the raw-format sniffer, cut at the size the first byte
//! says: the verdict only settles, a skip is within the bytes, the number of
//! bytes asked for is more than there are and bounded, and at the end of the
//! input nothing is left undecided.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rawfmt::fuzzing::sniff_bytes(data) {
        panic!("{broken}");
    }
});
