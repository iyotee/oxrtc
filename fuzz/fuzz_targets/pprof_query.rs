//! The query of a profile capture (F21D2): `seconds` and `format` read within
//! the longest capture or refused by one fixed sentence, never by value.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::pprof_query(data) {
        panic!("{broken}");
    }
});
