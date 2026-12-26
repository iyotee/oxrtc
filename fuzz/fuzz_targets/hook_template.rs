//! A web hook's template and the values put into it (F23): `template NUL
//! value NUL value ...`, read in every context.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hooks::fuzzing::hook_template(data) {
        panic!("{broken}");
    }
});
