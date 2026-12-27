//! Two configuration documents, the loaded tree and a candidate: what a
//! reload compares by key path and hands to its components (F22RL1).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_api::fuzzing::reload_plan(data) {
        panic!("{broken}");
    }
});
