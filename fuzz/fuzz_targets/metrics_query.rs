//! A scrape's query string and its `Accept` and `Accept-Encoding` headers
//! (F21O2), split at the first two NULs: a query read within its bounds with
//! at most 16 filters, none empty or over 256 bytes, deterministic cache key,
//! written back and read again the same; the two headers never panic.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_metrics::fuzzing::metrics_query(data) {
        panic!("{broken}");
    }
});
