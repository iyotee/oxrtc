//! Any bytes into the Motion JPEG reader, as a sequence of pictures or as
//! multipart parts (the first byte says which and the size of the cut, the
//! second the bound): every picture starts at a start of image and ends at an
//! end of image, within the bound, and the cut gives the pictures of the whole.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rawfmt::fuzzing::mjpeg_raw(data) {
        panic!("{broken}");
    }
});
