//! The query string of a `/api/v1` list request (F21C1): `page` and
//! `per_page` read within their bounds or refused by name, never by value.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::control_query(data) {
        panic!("{broken}");
    }
});
