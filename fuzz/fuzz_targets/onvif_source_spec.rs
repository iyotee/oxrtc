//! The text of an `onvif://` source and the address a camera answers for it:
//! a device address without user information, a bounded profile choice, and
//! only ever a followed address on the host the user wrote.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_onvif_client::fuzzing::onvif_source(data) {
        panic!("{broken}");
    }
});
