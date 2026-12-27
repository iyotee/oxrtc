//! Any bytes into the H.264 and H.265 byte-stream reader, whole and cut at the
//! size the first byte says: every frame is valid length-prefixed units, the
//! times go forward, the first frame is a keyframe, nothing is held that was
//! not fed, and the cut gives the frames of the whole.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rawfmt::fuzzing::annexb_stream(data) {
        panic!("{broken}");
    }
});
