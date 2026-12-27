//! Any bytes into the MPEG-TS source (`TsSource`, the tracks and frames of a
//! transport stream), as they are, behind real tables, and as a program of the
//! kinds the input chooses with its PES shaped by the input and packets lost:
//! the same events in any pieces, every track's parameters valid, every picture
//! length-prefixed NAL units within the bound with its parameter sets in band
//! on a keyframe, no time negative, no frame before its track.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_mpegts::fuzzing::source_bytes(data) {
        panic!("{broken}");
    }
});
