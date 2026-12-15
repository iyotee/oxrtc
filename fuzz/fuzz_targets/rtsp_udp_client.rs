//! The datagrams of a camera read over UDP (F13C2): any sequence numbers,
//! lengths and spacing through the reorder buffer the RTSP client puts each
//! stream's packets in. Whatever arrives, packets come out strictly forward,
//! never one twice, nothing is held beyond the bounds, and every datagram is
//! delivered or counted as repeated or late.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtsp_client::fuzzing::udp_stream(data) {
        panic!("{broken}");
    }
});
