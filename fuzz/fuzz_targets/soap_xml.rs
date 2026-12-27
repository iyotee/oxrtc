//! Any bytes through the ONVIF crate's XML reader, bounded tree builder,
//! SOAP envelope parser and fault parser: bounds hold, no panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_onvif::fuzzing::soap_xml(data) {
        panic!("{broken}");
    }
});
