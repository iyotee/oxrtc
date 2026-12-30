//! A run of HLS segments and parts into one segment reader (HLS source, HSFM3):
//! any bytes with any context (map, key, discontinuity, program date, hint),
//! and valid segments with any decode times: read, skipped or refused, never a
//! panic, frames within their bounds, times never negative and never back on a
//! track.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hls_media::fuzzing_reader::reader_pushes(data) {
        panic!("{broken}");
    }
});
