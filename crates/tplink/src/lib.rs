//! TP-Link camera sources for oxrtc (F28-VENDORS): the Tapo and Vigi session
//! layer of tpl1 - authentication, key exchange and decryption, as a
//! library. Not yet a registered `oxrtc_core::SourceFactory` (tpl2 wires
//! `tapo://` and `vigi://` into the server, over [`crate::media`] once it
//! demuxes the decrypted MPEG-TS; this crate has no `media` module yet).
//!
//! | Module | What it holds |
//! |---|---|
//! | [`config`] | A session's typed configuration: host, credentials, channel, subtype, device id |
//! | [`digest`] | The admin-account password a camera's own challenge selects, and Vigi's password encoding |
//! | [`aes_cbc`] | AES-128-CBC over one block cipher, by hand, with a strict PKCS7 unpad |
//! | [`headers`] | A bounded `key: value` header-block parser, shared by [`head`] and [`multipart`] |
//! | [`head`] | A bounded HTTP/1.1 response head reader: status line and headers, no body |
//! | [`multipart`] | A bounded multipart-with-headers reader for the device's stream parts |
//! | [`request`] | The JSON session request this crate sends, and the `session_id` it reads back |
//! | `fake` | A camera in Rust behind the `fake` feature, for the proofs; never in a server build |
//! | [`session`] | Dials a camera, authenticates, exchanges keys and reads decrypted parts |
//!
//! The wire facts (challenge shape, Key-Exchange header, the two JSON
//! bodies) come from reading `pkg/tapo` and `internal/tapo` of go2rtc
//! 1.9.15, never from copying its code: this crate's lines are its own.
#![forbid(unsafe_code)]

mod aes_cbc;
pub mod config;
mod digest;
/// A Tapo or Vigi camera in Rust, for proofs (`fake` feature).
#[cfg(any(test, feature = "fake"))]
pub mod fake;
/// The harness of the fuzz target (`fuzz/`) and its stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
mod head;
mod headers;
mod multipart;
mod request;
pub mod session;

pub use config::{Brand, SessionConfig, Subtype};
pub use session::{Session, open};
