//! The file an `ffmpeg:` source may read (`ffmpeg.allow_files`): any text, by
//! either platform's rules, is refused or is a regular file under the root,
//! handed to FFmpeg as `file:` and its canonical path, never as an option.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_ffmpeg::fuzzing::paths_text(data) {
        panic!("{broken}");
    }
});
