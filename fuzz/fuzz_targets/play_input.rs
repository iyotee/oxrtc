//! What a request may name as a sound to play (`/api/ffmpeg`, `/api/streams?dst=&src=`):
//! any text, under any policy, is refused or reaches FFmpeg as one argument
//! that is not an option, a protocol outside the whitelist or a path outside
//! the media directories.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_ffmpeg::fuzzing::play_input(data) {
        panic!("{broken}");
    }
});
