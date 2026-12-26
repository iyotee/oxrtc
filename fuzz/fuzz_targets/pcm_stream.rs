//! Any bytes into the WAV reader or a raw PCM reader (the first byte says which
//! and the size of the cut): every frame is whole samples of at most 20 ms dated
//! by the samples before it, a raw stream comes back whole, and the cut gives
//! the frames of the whole.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rawfmt::fuzzing::pcm_stream(data) {
        panic!("{broken}");
    }
});
