//! A configuration text and a table of values, split at NUL: the `${NAME}`
//! expansion of a file source (F22LD2).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::config_expand(data) {
        panic!("{broken}");
    }
});
