//! The options of a source spec that more than one driver reads (D67):
//! `#media=`, `#header=Name: value` and `#fingerprint=sha256:...`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Err(broken) = oxrtc_core::spec_options::options_invariants(text) {
        panic!("{broken}");
    }
});
