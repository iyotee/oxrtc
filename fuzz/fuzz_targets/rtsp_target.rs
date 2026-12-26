//! An RTSP request URI's path and query: `path NUL query`. No panic; a name
//! that parses is a valid stream name with no `..` segment and no control
//! character; the query is kept as written; the control strip (`trackID=N`,
//! `streamid=N`) only takes a suffix off and ends. Its proptest twins are
//! `oxrtc-core`'s `any_bytes_read_as_a_target_keep_the_name_rules` and
//! `a_path_of_names_escapes_and_controls_keeps_the_target_rules`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_core::paths::fuzzing::target_bytes(data) {
        panic!("{broken}");
    }
});
