//! A configuration file with a `paths:` section (plan N-PATHS-REGEX, PF1):
//! the parser never panics, a refusal names no value of the text (each value
//! is read again with a mark after it), an accepted file stays within the
//! entry limit with every setting a key of the table, a secret never prints
//! in `Debug`, and the merged value of every key of every entry is defined.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::paths_config(data) {
        panic!("{broken}");
    }
});
