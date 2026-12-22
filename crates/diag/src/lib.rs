//! The span profiler and the pprof encoder of oxrtc (F21D1).
//!
//! A [`tracing`] [`Layer`](tracing_subscriber::Layer) ([`layer::layer`])
//! accumulates busy time per span path while a [`capture::CaptureGuard`]
//! runs, bounded by [`table::MAX_PATHS`]; [`pprof::encode`] turns the
//! result into pprof's `profile.proto` (what `go tool pprof` and most
//! flamegraph tools read), [`collapsed::render`] into collapsed-stack
//! text, [`top::render`] into a plain table a person reads with no other
//! tool.
//!
//! The span sites are [`oxrtc_core::prof_span!`], not anything in this
//! crate: `oxrtc-core` stays free of a dependency on `oxrtc-diag` (crates
//! never depend on each other; only the binary does), and names only the
//! `tracing` target ([`oxrtc_core::prof::PROF_TARGET`]) both sides agree
//! on.
//!
//! No network I/O, no `unsafe`. The native CPU sampler (Linux and macOS,
//! behind the `sampler` feature, F21D3) is [`native`]; the HTTP endpoints
//! that expose a capture are F21D2.

#![forbid(unsafe_code)]

pub mod capture;
pub mod collapsed;
/// The harness of the fuzz target (`fuzz/fuzz_targets/pprof_encode.rs`) and
/// its property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod fuzzing_tests;
pub mod heap;
pub mod intern;
pub mod layer;
pub mod native;
#[cfg(all(unix, feature = "sampler"))]
mod native_backend;
pub mod pprof;
mod proto;
pub mod table;
#[cfg(test)]
mod test_lock {
    //! `CAPTURING` is one process-wide flag and `cargo test` runs the tests
    //! of one crate in parallel threads of the same process, so every test
    //! that starts or stops a capture takes this lock first (an integration
    //! test in `tests/` is its own process and needs none of it).
    use std::sync::Mutex;

    pub(crate) static ONLY_ONE_CAPTURE_TEST_AT_A_TIME: Mutex<()> = Mutex::new(());
}
pub mod top;
/// A checker of the wire format, for the tests and the fuzz harness.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod wire;

pub use capture::{Busy, CaptureGuard, is_capturing, start};
pub use heap::{Account, Heap};
pub use layer::layer;
pub use native::{DEFAULT_HZ, MAX_HZ, NativeCapture, SamplerError, native_available, start_native, unavailable_reason};
pub use table::{Entry, MAX_PATHS, OVERFLOW_PATH, Row, SpanTable};
