//! Any bytes as a WS-Discovery datagram (F18 OVA4): no panic, bounded
//! lists, the text it is written back as reads again and the writing
//! settles, and the match rules that must be reflexive are.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_onvif::fuzzing::wsd_message(data) {
        panic!("{broken}");
    }
});
