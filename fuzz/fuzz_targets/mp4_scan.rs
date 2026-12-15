//! Any bytes into the production fragmented MP4 reader (`oxrtc_mp4::read`):
//! as a file, as the parts after a valid init segment, and as that file with
//! its `mvhd` patched. Every sample inside the file, `valid_len` within it,
//! the file cut to `valid_len` scanning to the same samples.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_mp4::fuzzing_read::scan_bytes(data) {
        panic!("{broken}");
    }
});
