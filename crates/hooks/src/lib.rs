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
//! protocol crate does. The delivery engine sends web requests through
//! `oxrtc-http-client` and nothing else: no command is ever run (a hook is a
//! web request; command hooks are not built: a MediaMTX `curl` line is
//! translated into one, [`translate`]).

#![forbid(unsafe_code)]

pub mod config;
mod curl_args;
mod curl_line;
pub mod deliver;
pub mod demand;
pub mod engine;
pub mod event;
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
pub mod guard;
pub mod kind;
pub mod mediamtx;
pub mod queue;
pub mod render;
pub mod retry;
pub mod rfc3339;
pub mod scrub;
pub mod secret;
pub mod section;
pub mod select;
pub mod sign;
mod split;
pub mod stats;
pub mod sugar;
pub mod template;
pub mod translate;
pub mod transport;
pub mod url;
pub mod watch;
mod worker;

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
