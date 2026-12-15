//! Any bytes as a CMAF / fragmented MP4 init segment (HLS source, HSFM1), and a
//! valid one cut and mutated by them: parsed or refused, never a panic, at most
//! eight tracks, every parameter set within its bound, every track the core
//! accepts or an unsupported one with a reason.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hls_media::fuzzing::init_bytes(data) {
        panic!("{broken}");
    }
});
