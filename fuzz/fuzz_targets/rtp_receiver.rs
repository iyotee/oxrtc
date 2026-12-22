//! The receiving rules of a listening RTP source (F14 RAWNET2): datagrams of
//! any shape, in any order, from any sender, through the header check, the
//! sender lock, the reorder window and the packets-a-second ceiling.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rawnet::fuzzing::receiver(data) {
        panic!("{broken}");
    }
});
