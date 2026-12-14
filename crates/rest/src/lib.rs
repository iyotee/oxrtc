//! The bounded HTTPS client every vendor cloud crate (Ivideon, Flussonic,
//! Ring, Nest, Yandex and the ones after them) sends its REST calls through,
//! and the contract a vendor's account credentials are kept by.
//!
//! A ninth helper crate, with the exception `CLAUDE.md` allows `crates/net`
//! and `crates/depacketize`: protocol crates depend on the core (and on
//! `crates/net` and `crates/depacketize`) only, never on each other and
//! never on `oxrtc-http-client` (that crate is a protocol crate itself, the
//! `http://`/`https://` camera source: a vendor crate reaching for it would
//! be one protocol crate depending on another). `oxrtc-rest` is the third
//! such exception, recorded in `docs/DECISIONS.md` (D89): built on
//! `oxrtc-net`'s TCP connect and TLS (certificate verification always on — a
//! vendor's cloud API is never offered `#insecure`), `hyper`'s HTTP/1.1, and
//! nothing from `oxrtc-http-client`.
//!
//! - [`Client`] and [`ClientConfig`]: the request builder ([`RequestBuilder`]
//!   through [`Client::get`]/[`post`](Client::post)/[`put`](Client::put)),
//!   JSON/form/raw bodies, a bearer header that redacts itself, same-origin
//!   redirects with cookies and `Authorization` kept, cross-origin ones
//!   without them, a body cap, a per-request deadline and a per-client limit
//!   on requests in flight.
//! - [`jar`]: the cookie jar, bounded, scoped to the host and path RFC 6265
//!   gives a cookie.
//! - [`RestError`]: why a request failed, never repeating a header, a body
//!   or a URL's query (a vendor's token may be in it).
//!
//! The endpoint override rule (C-ENDPOINT): a vendor's API base URL is read
//! by the caller from the configuration file's `vendors.<name>.base_url`
//! (`docs/CONFIGURATION.md`) — never from a source's own URL fragment, so
//! that a stored account's token is never sent to a host an API caller named
//! on the fly. This crate takes the URL it is given and does not resolve
//! vendor names itself.
#![forbid(unsafe_code)]

mod client;
mod connection;
mod error;
/// The harness of the cookie parser, for the fuzz target (`fuzz/`) and the
/// property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
pub mod jar;
mod redirect;

pub use client::{Client, ClientConfig, DEFAULT_BODY_CAP, RequestBuilder, RestResponse};
pub use error::RestError;
pub use redirect::MAX_REDIRECTS;
