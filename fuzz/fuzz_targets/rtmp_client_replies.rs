//! Any bytes a server sends a player after the handshake, in any split, and
//! as a list of messages (CLI3): never a panic, `play` sent once at most,
//! nothing said after an end, every message the client would send writable.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtmp::fuzzing::client_bytes(data) {
        panic!("{broken}");
    }
});
