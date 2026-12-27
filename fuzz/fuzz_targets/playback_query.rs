//! The query of the playback routes: `list` and `get`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_playback::fuzzing::playback_query(data) {
        panic!("{broken}");
    }
});
