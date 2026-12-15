//! Any bytes as an HLS playlist (media or multivariant), as an attribute list
//! and as a `CODECS` list (HLS source, HSPL1/HSPL2), and a valid playlist cut
//! and mutated by them: parsed or refused with a reason that quotes nothing,
//! the limits held, the canonical text parsing back equal, and the variant
//! selector answering inside the list.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hls_playlist::fuzzing::playlist_bytes(data) {
        panic!("{broken}");
    }
    if let Err(broken) = oxrtc_hls_playlist::fuzzing::attribute_bytes(data) {
        panic!("{broken}");
    }
});
