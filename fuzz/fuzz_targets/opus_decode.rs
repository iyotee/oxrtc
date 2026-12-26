//! Opus packets and losses, as a script, through the decoder at each of its
//! rates: a packet gives the samples its TOC states and no more than 120 ms, a
//! refused packet gives nothing, a concealment gives its size rounded down to
//! 2.5 ms, and the counters agree.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_audio::fuzzing::opus_bytes(data) {
        panic!("{broken}");
    }
});
