//! Any bytes into the incremental MPEG-TS demuxer, whole and in pieces with
//! small bounds, and a stream written from them with packets lost, repeated
//! and flagged: the same events in any pieces, the bytes held within the
//! bound, no PES that was not written whole.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_mpegts::fuzzing::demux_bytes(data) {
        panic!("{broken}");
    }
});
