//! The text of a slate: a template and a stream's name through the expansion,
//! the layout and the raster.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_slate::fuzzing::slate_text(data) {
        panic!("{broken}");
    }
});
