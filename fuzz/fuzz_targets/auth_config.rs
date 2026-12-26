//! The text of a configuration file, read for its users (F20A3): built or refused
//! with the key named, no file opened, no password in a refusal or a `Debug`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_auth::fuzzing::config(data) {
        panic!("{broken}");
    }
});
