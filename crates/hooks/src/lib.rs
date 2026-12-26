//! Web hooks of oxrtc (F23, `docs/HOOKS.md`).
//!
//! This part of the crate is the vocabulary every other part and every
//! other lane codes against: the event catalogue ([`kind::EventKind`], the
//! names of `docs/HOOKS.md`'s table, never renamed, only added), the
//! envelope a receiver reads ([`event::HookEvent`], [`event::EventFactory`]),
//! and the table that maps MediaMTX's `runOn*` hooks onto the catalogue
//! ([`mediamtx`]), measured on MediaMTX 1.21.3.
//!
//! A helper crate like `oxrtc-net`: the binary and the API depend on it, no
//! protocol crate does. No network I/O and no command is ever run here (a
//! hook is a web request; command hooks are not built).

#![forbid(unsafe_code)]

pub mod config;
pub mod event;
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
pub mod kind;
pub mod mediamtx;
pub mod render;
pub mod rfc3339;
pub mod secret;
pub mod section;
pub mod select;
pub mod sugar;
pub mod template;
pub mod url;

#[cfg(test)]
mod catalogue_doc_tests;
#[cfg(test)]
mod event_tests;
#[cfg(test)]
mod fuzzing_tests;
#[cfg(test)]
mod mediamtx_tests;
#[cfg(test)]
mod rfc3339_tests;
