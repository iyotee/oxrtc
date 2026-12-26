//! A list of `OXRTC_*` variables, separated by NUL, each `NAME=value`: the
//! environment overrides of the configuration (F22KY3).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::config_env(data) {
        panic!("{broken}");
    }
});
