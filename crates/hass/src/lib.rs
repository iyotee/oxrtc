//! Home Assistant for oxrtc.
//!
//! This is the crate of the `hass:` source (N-HASS). What is here today is its
//! file side (HASIMP1): [`files`] reads Home Assistant's own `.storage` files
//! and turns every camera config entry into a [`files::Candidate`] - a source
//! oxrtc can read straight away, a camera only the live API can serve, or one
//! that cannot be served at all, each with the reason. No network is touched:
//! every reader is a function over bytes, so it is fuzzed and tested without a
//! Home Assistant.
//!
//! Secrets (a `stream_source` with a password, a stored login) are held in
//! [`oxrtc_core::spec::SourceSpec`], whose `Debug` and `Display` are
//! redacted; the one place that hands the text out is
//! [`oxrtc_core::spec::SourceSpec::expose`], which a reviewer can grep.
#![forbid(unsafe_code)]

pub mod files;

/// The harness of the `hass_storage` and `hass_entries` fuzz targets.
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;

#[cfg(test)]
mod fuzzing_tests;
