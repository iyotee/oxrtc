//! Any bytes as a frame from Home Assistant's WebSocket: parsed or refused,
//! every string within the input and the error cap, a batch within its bound.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hass::fuzzing::ws_message(data) {
        panic!("{broken}");
    }
});
