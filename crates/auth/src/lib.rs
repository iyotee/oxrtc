//! Authentication of oxrtc (F20, `docs/AUTH.md`).
//!
//! This crate holds the engine's pure parts, one module per responsibility:
//!
//! - [`credential`]: [`Secret`], what a user's `pass:` can be (plain, `sha256:`,
//!   Argon2, bcrypt, a Digest key, a file) read from text with its bounds;
//! - [`hashing`]: making those lines (`oxrtc auth hash`) and the Digest keys;
//! - [`verify`]: checking a password against a secret, behind a gate that
//!   bounds the hashing work;
//! - [`pattern`], [`permission`], [`user`]: what a user may do, on which streams,
//!   through which protocols, from which addresses;
//! - [`config`], [`assemble`]: the `auth:` section read from the file (and
//!   MediaMTX's spellings of it), the legacy keys, the start-up refusals;
//! - [`engine`]: the internal method, [`oxrtc_core::auth::Authorizer`] over a
//!   list of users; [`legacy`]: the old keys as users; [`digest`]: RFC 2617 and
//!   7616 responses;
//! - [`http_backend`]: the `http` method, a backend asked with MediaMTX's
//!   payload ([`http_config`] reads `auth.http`, [`http_reply`] its answers);
//! - [`jwt`]: JSON Web Token verification (signature, claims, key families,
//!   and the JWKS fetched, kept and renewed: `jwt::keyset`);
//! - [`transport`]: what the engine asks of the network, as a trait the binary
//!   implements;
//! - `testkit` (that feature only): the principals and the decision table the
//!   tests of every listener reproduce.
//!
//! Nothing here opens a socket. A secret is never shown: every error names
//! what is wrong and never quotes the text it read.
#![forbid(unsafe_code)]

pub mod assemble;
pub mod config;
pub mod credential;
pub mod digest;
pub mod engine;
pub mod hashing;
pub mod http_backend;
mod http_cache;
pub mod http_config;
mod http_payload;
pub mod http_reply;
pub mod jwt;
pub mod legacy;
pub mod pattern;
pub mod permission;
pub mod transport;
pub mod user;
pub mod verify;

#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
#[cfg(any(test, feature = "fuzzing"))]
mod fuzzing_names;
#[cfg(any(test, feature = "fuzzing"))]
mod http_fuzzing;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;

pub use credential::{MAX_SECRET_BYTES, Options, Secret, SecretError, SecretKind};
pub use hashing::{Ha1Algorithm, REALM};
pub use verify::{Verdict, Verifier, VerifierStats};
