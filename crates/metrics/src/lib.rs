//! The Prometheus and OpenMetrics exposition writer of oxrtc (F21O2).
//!
//! * [`Builder`] collects families and series under a cap
//!   (`metrics.max_series`), refusing and counting what cannot be written;
//!   [`render`] writes the finished [`Page`] as Prometheus text 0.0.4 or
//!   OpenMetrics 1.0.0 ([`Format`]).
//! * [`compat`] writes MediaMTX 1.21.3's families, names and labels, the
//!   section comments, the deprecated duplicates and the zero rows, from a
//!   table, with MediaMTX's `type=`/`path=`/`rtsp_session=`... filters
//!   ([`query`]).
//! * [`negotiate`] reads `Accept` and `Accept-Encoding`; [`cache`] makes
//!   concurrent scrapes share one render.
//!
//! No network I/O and no `unsafe`; this crate does not depend on any other
//! of oxrtc's. The binary's adapters (F21O3) feed it from the hub, the
//! sessions and the API.

#![forbid(unsafe_code)]

pub mod builder;
pub mod cache;
pub mod compat;
/// The harnesses of the fuzz targets (`fuzz/fuzz_targets/metrics_render.rs`
/// and `metrics_query.rs`) and their property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
pub mod gzip;
pub mod model;
pub mod name;
pub mod negotiate;
pub mod query;
pub mod text;

pub use builder::{Builder, DEFAULT_MAX_SERIES, HARD_MAX_SERIES, Losses, Page};
pub use model::{Family, Histogram, Kind, Series, Value};
pub use text::{Format, render, render_into};
