//! The hot-path span helper the profiler (`oxrtc-diag`, F21D1) reads.
//!
//! This crate stays free of network I/O and of any dependency on `oxrtc-diag`
//! (crates never depend on each other: only the binary does); it only
//! names the `tracing` target every profiled call site shares, so the
//! profiler's layer can select exactly these spans and nothing else.
//!
//! [`prof_span!`] costs the disabled-callsite check (one atomic load inside
//! the layer's filter) when no capture is running: see `oxrtc_diag::layer`.
//! Why spans and not a sampler first: a sampling profiler needs signals or
//! thread suspension (unsafe), which this workspace forbids; a native
//! sampler for Linux and macOS, behind a feature, is F21D3.

/// The `tracing` target every [`prof_span!`] site uses.
pub const PROF_TARGET: &str = "oxrtc_prof";

#[doc(hidden)]
pub use tracing as __tracing;

/// Creates and enters a profiling span for the current scope.
///
/// `$name` must be a `&'static str` literal: the profiler never allocates a
/// span name on the hot path. The returned guard
/// ([`tracing::span::EnteredSpan`]) must be held until the profiled section
/// ends; it exits the span when dropped. Never hold it across an `.await`
/// (it is meant for a synchronous section); an asynchronous one is spanned
/// with [`tracing::Instrument`] instead, over the same [`PROF_TARGET`].
///
/// ```
/// fn hot_path() {
///     let _p = oxrtc_core::prof_span!("hot_path");
///     // ... the profiled work ...
/// }
/// ```
#[macro_export]
macro_rules! prof_span {
    ($name:literal) => {
        $crate::prof::__tracing::span!(
            target: $crate::prof::PROF_TARGET,
            $crate::prof::__tracing::Level::TRACE,
            $name
        )
        .entered()
    };
}

#[cfg(test)]
mod tests {
    #[test]
    fn prof_span_enters_and_exits() {
        // No subscriber is installed: the span is disabled and the macro
        // still compiles and runs to nothing (the whole point of the
        // disabled-callsite path).
        let _p = crate::prof_span!("tests_hot_path");
    }
}
