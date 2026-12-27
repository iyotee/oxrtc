//! Any bytes as an ONVIF answer or request, through every typed parser of
//! the Device, Media and Media2 messages (F18 OVA3): no panic, bounded lists.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_onvif::fuzzing::onvif_response(data) {
        panic!("{broken}");
    }
});
