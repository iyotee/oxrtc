//! The query of `POST /api/stream.ts` and `POST /api/stream` and the head of the body they read (a
//! query string, a NUL, the head): `dst` is refused as a stream name or is one a recorder could write
//! as a file name, and the sniffer's verdict on the head is stable and stays inside it.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::ingest_query(data) {
        panic!("{broken}");
    }
});
