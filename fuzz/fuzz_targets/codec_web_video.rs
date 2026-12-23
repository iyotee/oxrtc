//! Any bytes through every web video parser of `oxrtc-codec` (VP8 frame tags and
//! key frames, VP9 uncompressed headers and superframe indexes, AV1 OBUs,
//! sequence headers and frame header starts, `leb128`, `vpcC`, `av1C`): nothing
//! panics, what a parser reports lies within the input, the pieces a splitter
//! returns add up to the input, every parameter set it builds passes the core's
//! constructor, and what is built reads back to the facts it came from.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_codec::fuzzing_web::web_video(data) {
        panic!("{broken}");
    }
});
