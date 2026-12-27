//! One Home Assistant config entry whose `data`, `options` and `title` are JSON
//! of any type: it reads, its adapter answers, and no stored value shows in a
//! Debug.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hass::fuzzing::entries_bytes(data) {
        panic!("{broken}");
    }
});
