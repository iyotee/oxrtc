//! Any bytes into the FLV reader of RTMP and HTTP-FLV, cut into reads of a
//! size the input chooses: the same events whatever the cut, nothing held past
//! a tag, tracks before frames, video from a keyframe, frames that add up.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_flv::fuzzing::flv_bytes(data) {
        panic!("{broken}");
    }
});
