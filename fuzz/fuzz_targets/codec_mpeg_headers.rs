//! Any bytes through every MPEG parser of `oxrtc-codec` (MPEG-4 Part 2,
//! MPEG-1/2 video, MPEG audio, AC-3 and E-AC-3, LATM, KLV): nothing panics, what
//! a parser reports lies within the input, every parameter set it builds passes
//! the core's constructor.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_codec::fuzzing_mpeg::mpeg_headers(data) {
        panic!("{broken}");
    }
});
