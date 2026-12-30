//! Any bytes as an ONVIF Imaging, PTZ or Events message, a notification, a
//! topic set or a duration (F18 OVA5): no panic, bounded lists, stable
//! writing.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_onvif::fuzzing::onvif_events(data) {
        panic!("{broken}");
    }
});
