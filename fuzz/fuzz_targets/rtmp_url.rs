//! Any bytes as an `rtmp(s|x)://` URL: parsing never panics, the stream key
//! and any credential never show in the redacted `Display`/`Debug` form,
//! `tc_url` carries no key, and the TLS policy never panics and never
//! applies to a plain `rtmp://` URL (CLI2).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Err(broken) = oxrtc_rtmp::fuzzing::url_invariants(text) {
        panic!("{broken}");
    }
});
