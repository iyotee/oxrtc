//! The reader of a source's `#drawtext=` value: never a panic, and what it accepts is
//! a filter in which no `,` `;` `[` `]` is free to continue the filter graph, whose
//! options are all of the table, whose font is one of the configured list, and which
//! reads back as itself.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_ffmpeg::fuzzing::drawtext_value(data) {
        panic!("{broken}");
    }
});
