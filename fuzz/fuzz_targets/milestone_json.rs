//! The JSON of an XProtect gateway: token, session, candidates (F29 WH3).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::milestone_json(data) {
        panic!("{broken}");
    }
});
