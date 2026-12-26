//! The `?interface=` of a listening source's URL (D71): read or refused, what
//! is read written back the same, and a group joined only on the host's own
//! addresses and indexes.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_net::fuzzing::interface_text(data) {
        panic!("{broken}");
    }
});
