//! Any messages, in any order, into an RTMP server session: the replies stay
//! bounded, nothing is published or played before a connect, media comes only
//! from a stream that publishes, and a dropped connection releases its claims.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtmp::fuzzing::commands_bytes(data) {
        panic!("{broken}");
    }
});
