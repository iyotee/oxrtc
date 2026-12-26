//! A talker's session on the RTSP server as bytes: a `Require` value up to the
//! first zero byte, then the interleaved RTP packets of the client and the
//! speaker's formats. A `551` names at most four tags, cleaned; the back
//! channel is served only when offered; every packet read is a payload of the
//! packet; the clock never jumps by more than half its range; the cap lets
//! through no more than twice the real time and a second; the lines of a
//! description read back as `sendonly` audio media. Its proptest twins are
//! `rtsp_talk_random_bytes` and `rtsp_talk_plausible_sessions`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtsp_server::fuzzing::rtsp_talk(data) {
        panic!("{broken}");
    }
});
