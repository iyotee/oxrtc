//! The packets of a publisher over UDP: any order, any gaps, through the reorder buffer, the
//! reception counters and the depacketizer. See `oxrtc_rtsp_server::fuzzing::rtp_ingest`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtsp_server::fuzzing::rtp_ingest(data) {
        panic!("{broken}");
    }
});
