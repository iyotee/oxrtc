//! A user's `ips` list (F20A1), one entry a line: every network read prints back as itself and contains its own address, a list never holds more than 64, a refusal never quotes the entry.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_auth::fuzzing::cidr(data) {
        panic!("{broken}");
    }
});
