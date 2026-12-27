//! Home Assistant's three storage files in one input (config entries, entity
//! registry, device registry, cut at 0x1E): read or refused within the bounds,
//! no panic, the join of them well formed, no secret in a Debug.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hass::fuzzing::storage_bytes(data) {
        panic!("{broken}");
    }
});
