//! A Tapo/Vigi camera's device-stream parts and their AES-128-CBC decrypt,
//! cut at the chosen read size: the same parts whatever the cuts, bounded,
//! never a panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_tplink::fuzzing::tapo_stream_bytes(data) {
        panic!("{broken}");
    }
});
