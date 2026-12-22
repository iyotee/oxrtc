//! The SDP and the options of a listening RTP source (`rtp://`, `udp+rtp://`;
//! F14 RAWNET2): any bytes as an SDP, as the `#sdp=` of a source, and as the
//! shorthands and the query of one.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rawnet::fuzzing::sdp(data) {
        panic!("{broken}");
    }
});
