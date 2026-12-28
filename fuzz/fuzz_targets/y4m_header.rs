//! The reader of the YUV4MPEG2 file `stream.y4m` passes on: never a panic, a header
//! that is small and bounded, and the frames after it walked to the same end
//! whatever the way the bytes are cut.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_ffmpeg::fuzzing::y4m_header(data) {
        panic!("{broken}");
    }
});
