//! Any bytes as one message of a WebSocket signalling dialect (F29 WS1, WS2).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_webrtc::fuzzing::ws_signal(data) {
        panic!("{broken}");
    }
});
