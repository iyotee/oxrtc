//! Any bytes into the AMF readers of RTMP and FLV (AMF0, AMF3 behind its
//! switch marker, the AMF3 message): within the bounds whatever the input,
//! and what AMF0 can say written and read back the same.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_flv::fuzzing::amf_bytes(data) {
        panic!("{broken}");
    }
});
