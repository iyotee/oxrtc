//! Authentication of oxrtc (F20, `docs/AUTH.md`).
//!
//! This crate holds the engine's pure parts, one module per responsibility:
//!
//! - [`credential`]: [`Secret`], what a user's `pass:` can be (plain, `sha256:`,
//!   Argon2, bcrypt, a Digest key, a file) read from text with its bounds;
//! - [`hashing`]: making those lines (`oxrtc auth hash`) and the Digest keys;
//! - [`verify`]: checking a password against a secret, behind a gate that
//!   bounds the hashing work;
//! - [`jwt`]: JSON Web Token verification (signature, claims, key families).
//!
//! Nothing here opens a socket. A secret is never shown: every error names
//! what is wrong and never quotes the text it read.
#![forbid(unsafe_code)]

pub mod credential;
pub mod hashing;
pub mod jwt;
pub mod verify;

#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;

pub use credential::{MAX_SECRET_BYTES, Options, Secret, SecretError, SecretKind};
pub use hashing::{Ha1Algorithm, REALM};
pub use verify::{Verdict, Verifier, VerifierStats};
