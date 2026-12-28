//! Home Assistant for oxrtc (N-HASS, stream hasapi): the `hass:` source's
//! client of Home Assistant's WebSocket API. A protocol crate: it depends on
//! `oxrtc-core` and `oxrtc-net` and on no other protocol crate.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`spec`] | The three spellings of a `hass:` source and their fragments, every refusal named |
//! | [`settings`] | The bounds and the trust a client runs with (what `hass:` in the configuration becomes) |
//! | [`token`] | Where an access token comes from: written down, or read from a file at each connection |
//! | [`error`] | [`HassError`], and how each failure maps to a `SourceError` class |
//! | [`files`] | Home Assistant's own `.storage` files and the camera adapters (HASIMP1): bytes in, [`files::Candidate`]s out, no network |
//! | [`ws`] | Home Assistant's framing (`conn`) and the command multiplexer (`mux`) over `oxrtc_net::ws` |
//! | [`api`] | Typed calls: ping, `camera/capabilities`, the camera listing, unsubscribe |
//! | [`seam`], [`index`], [`resolve`] | The names of Home Assistant's own files (HASIMP2): the index followed as the files change, the key order, and the trait the drivers ask |
//! | [`modes`] | The stream modes: `webrtc` (HASAPI3), the current protocol of `camera/webrtc/*` over the shared client engine |
//! | [`pool`] | One shared connection per instance, reference counted, closed 30 s after its last user |
//! | [`driver`] | The registered `hass` scheme: its factory and its driver |
//! | `fake` | A Home Assistant in Rust behind the `fake` feature, for the proofs; never in a server build |
//!
//! The wire facts come from Home Assistant 2026.11.3's own source
//! (`components/websocket_api`) and from reading go2rtc 1.9.15's
//! `pkg/hass`, never from copying code.
#![forbid(unsafe_code)]

pub mod api;
pub mod driver;
pub mod error;
/// A Home Assistant in Rust, for the proofs (`fake` feature).
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod files;
pub mod index;
pub mod modes;
pub mod pool;
pub mod resolve;
pub mod seam;
pub mod settings;
pub mod spec;
mod static_run;
pub mod token;
pub mod ws;

/// The harnesses of the `hass_storage` and `hass_entries` fuzz targets.
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;

#[cfg(test)]
mod fuzzing_tests;

pub use error::HassError;
pub use settings::Settings;
pub use spec::HassSpec;
