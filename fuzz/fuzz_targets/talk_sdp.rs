//! The speaker lines of a camera's DESCRIBE answer (F12A3): any bytes as the
//! body of the answer to a request for the backchannel, once whole and once
//! after a valid head and audio line. At most eight lines, each a format the
//! core names and reads back, an AAC configuration of at most 256 bytes.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtsp_client::fuzzing::talk_sdp(data) {
        panic!("{broken}");
    }
});
