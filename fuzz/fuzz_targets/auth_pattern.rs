//! A permission's path pattern and a name, split at the first NUL (F20A3): a name matches itself, `""` matches everything, a `~` expression or a glob matches in time bounded by the input (no backtracking), a refusal never quotes the patt.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_auth::fuzzing::pattern(data) {
        panic!("{broken}");
    }
});
