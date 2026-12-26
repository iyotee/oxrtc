//! The JSON body of the path configuration routes (N-PATHS-REGEX PA2): read
//! within MediaMTX's types or refused in its words, quoting no value; an accepted
//! body shows as JSON that reads back as the same settings.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::paths_body(data) {
        panic!("{broken}");
    }
});
