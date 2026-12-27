//! A WS-Discovery stream of datagrams, from several sources, through the
//! bounded envelope reader and the device collector.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_wsd::fuzzing::wsd_datagram(data) {
        panic!("{broken}");
    }
});
