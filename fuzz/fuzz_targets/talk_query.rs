//! What a request asks to play on a camera (`POST /api/ffmpeg`, `POST /api/streams?dst=&src=`):
//! refused, or read into one request that holds the bounds of its input, gain and duration.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::talk_query(data) {
        panic!("{broken}");
    }
});
