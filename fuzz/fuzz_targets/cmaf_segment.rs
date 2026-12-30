//! Any bytes as a CMAF / fragmented MP4 media segment read against an init
//! segment (HLS source, HSFM2), and valid segments cut and mutated by them:
//! read or skipped, never a panic, every frame in the core's length-prefixed
//! form within its bounds, every track change one the core accepts, what is
//! handed back bounded by what was given.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hls_media::fuzzing_segment::segment_bytes(data) {
        panic!("{broken}");
    }
});
