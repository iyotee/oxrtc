//! Any bytes into the ADTS reader, whole and cut at the size the first byte
//! says: every frame is a payload of an ADTS frame after its track, the times
//! of a run go forward, nothing more than a chain of three frames is held, and
//! the cut gives the frames of the whole.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rawfmt::fuzzing::adts_stream(data) {
        panic!("{broken}");
    }
});
