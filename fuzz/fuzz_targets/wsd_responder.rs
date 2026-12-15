//! A stream of datagrams, from sources on and off the local subnets, at
//! moments the input chooses, through the WS-Discovery responder: never more
//! answers than its limits, never one past 4 KiB, never one to a spoofed
//! source or to a request that matches nothing.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_wsd::fuzzing::wsd_responder(data) {
        panic!("{broken}");
    }
});
