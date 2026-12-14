//! Home Assistant for oxrtc (N-HASS, stream hasapi): the `hass:` source's
//! client of Home Assistant's WebSocket API. A protocol crate: it depends on
//! `oxrtc-core` and `oxrtc-net` and on no other protocol crate.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`spec`] | The three spellings of a `hass:` source and their fragments, every refusal named |
//! | [`settings`] | The bounds and the trust a client runs with (what `hass:` in the configuration becomes) |
//! | [`error`] | [`HassError`], and how each failure maps to a `SourceError` class |
//! | [`ws`] | Home Assistant's framing (`conn`) and the command multiplexer (`mux`) over `oxrtc_net::ws` |
//! | [`api`] | Typed calls: ping, `camera/capabilities`, the camera listing, unsubscribe |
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
pub mod pool;
pub mod settings;
pub mod spec;
pub mod ws;

pub use error::HassError;
pub use settings::Settings;
pub use spec::HassSpec;
