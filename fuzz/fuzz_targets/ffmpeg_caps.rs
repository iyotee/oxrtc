//! The readers of what FFmpeg prints about itself (`-version`, `-decoders`, `-filters`,
//! `-hwaccels`, `-devices`, `-protocols`) and the flags the answer decides: never a panic,
//! every name a short word of the text, the sets bounded, a listing the sum of its lines.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_ffmpeg::fuzzing::caps_listing(data) {
        panic!("{broken}");
    }
});
