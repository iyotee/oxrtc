//! A web route's path in MediaMTX's layout (`/<name>/<action>[/<id>]`). No
//! panic; the name is never empty nor holds a dot segment; the parts joined
//! give the path back. Its proptest twin is `oxrtc-core`'s
//! `a_web_path_of_names_and_actions_keeps_the_tail_rules`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_core::paths::fuzzing::route_tail_bytes(data) {
        panic!("{broken}");
    }
});
