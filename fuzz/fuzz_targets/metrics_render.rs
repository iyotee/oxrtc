//! The exposition writer of `oxrtc-metrics` (F21O2): arbitrary families,
//! label names and values, kinds and values offered to a builder with a
//! small series cap; every series is kept, dropped or rejected, and both
//! text formats are read back by an independent line reader.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_metrics::fuzzing::metrics_render(data) {
        panic!("{broken}");
    }
});
