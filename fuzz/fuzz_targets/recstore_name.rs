//! A recording path template, a stream name and a file path: a template is
//! refused or makes paths under its root that the platform reads as written and
//! that are read back as the same stream and time.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_recstore::fuzzing::recstore_name(data) {
        panic!("{broken}");
    }
});
