//! The datagrams of a listening MPEG-TS source (`udp://`, `udp+mpegts://`; F14
//! RAWNET3): lost, repeated, cut short, swapped and from several senders,
//! through the sender lock, the queue's bound and the transport-stream reader;
//! and a stream cut anywhere gives the frames of the same bytes read whole.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rawnet::fuzzing::udp_source(data) {
        panic!("{broken}");
    }
});
