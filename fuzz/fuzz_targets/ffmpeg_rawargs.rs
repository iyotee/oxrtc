//! The checker of inline `#raw=` and `#input=` arguments: never a panic, and what it
//! accepts is options of the table with values of their kinds, no path, no second
//! input, and it reads back as itself.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_ffmpeg::fuzzing::rawargs_text(data) {
        panic!("{broken}");
    }
});
