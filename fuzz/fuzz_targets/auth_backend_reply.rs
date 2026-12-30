//! What an authentication backend may answer (F20X4): a status and a body read
//! into allow, deny or unavailable, and the line quoted in the log.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_auth::fuzzing::backend_reply(data) {
        panic!("{broken}");
    }
});
