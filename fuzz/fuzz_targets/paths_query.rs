//! The query string of `GET /api/paths` (N-PATHS-REGEX PA1): `itemsPerPage` and
//! `page` read within their bounds or refused in Go's words, quoting little.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::paths_query(data) {
        panic!("{broken}");
    }
});
