//! G.722 and G.726 (the four rates, both packings) on any bytes read as a code stream and as
//! samples, in pieces of the chosen size and in one piece: two samples a byte
//! out of the decoder, a byte a pair out of the encoder, and the same output
//! whatever the cuts.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_audio::fuzzing::adpcm_bytes(data) {
        panic!("{broken}");
    }
});
