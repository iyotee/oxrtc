//! oxrtc as an ONVIF device (F18 stream C, D199): the service core and the
//! device's own authentication. No socket, no clock of its own, no HTTP
//! server: a [`Request`] goes in, a [`Response`] comes out, so the same core
//! serves `/onvif/` on the API's listener and the optional listener of its
//! own (`onvif.listen`), and so that a fuzz target can drive it with any
//! bytes.
//!
//! - [`service`]: [`DeviceService`], [`Request`], [`Response`], [`Settings`]:
//!   the operation is chosen by the body's namespace and local name, never by
//!   the path; the answer is in the SOAP version the request came in.
//! - [`auth`], [`digest`], [`limits`]: WS-Security, HTTP Digest (RFC 7616) and
//!   Basic; the operations that need no credential; the limiter of failed
//!   attempts; every bound.
//! - `device_ops`: the Device service's operations over the typed messages
//!   of `oxrtc-onvif`.

pub mod auth;
pub mod device_ops;
pub mod digest;
pub mod limits;
mod nc;
pub mod service;

#[cfg(feature = "fuzzing")]
pub mod fuzzing;
#[cfg(all(test, feature = "fuzzing"))]
mod fuzzing_tests;

pub use auth::{AuthConfig, Authenticator, Credential, Scheme, Verdict, is_pre_auth};
pub use device_ops::derived_serial;
pub use limits::{FailureLimiter, Limits};
pub use service::{Clock, DeviceService, Identity, Request, Response, Settings, SystemClock};
