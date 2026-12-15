//! A YAML document and the secrets planted in it, split at NUL: the printer of
//! the effective configuration (F22LD3).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::config_print(data) {
        panic!("{broken}");
    }
});
