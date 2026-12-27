//! A datagram of the shared RTCP socket, and an item of a UDP reader's queue: any bytes. See
//! `oxrtc_rtsp_server::fuzzing::udp_datagram`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtsp_server::fuzzing::udp_datagram(data) {
        panic!("{broken}");
    }
});
