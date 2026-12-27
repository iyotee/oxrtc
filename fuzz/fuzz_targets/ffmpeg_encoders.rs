//! The two readers of FFmpeg's text a hardware probe has (`ffmpeg -encoders` and the
//! error output of a failed probe): never a panic, the listing the sum of its lines,
//! and no credential in the reason that reaches the log and the API.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_ffmpeg::fuzzing::encoder_listing(data) {
        panic!("{broken}");
    }
});
