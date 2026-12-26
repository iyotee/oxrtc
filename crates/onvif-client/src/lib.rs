//! ONVIF device client for oxrtc (GAP F18, stream B, `OVB1`): the
//! camera-facing SOAP session that `onvif://` and the control API (`OVB2` to
//! `OVB6`) are built on.
//!
//! [`http`] sends one SOAP envelope at a time to a device over a reused
//! HTTP(S) connection, with the deadlines, the answer cap and the redirect
//! policy a hostile camera must be held to (`THREAT_MODEL.md`); [`httpauth`]
//! answers a `401` with HTTP Digest or Basic; [`xaddr`] applies the host rule to
//! the addresses a camera announces. The rest of the ladder
//! (`GetSystemDateAndTime`, WS-Security `PasswordDigest`, `PasswordText`)
//! and service discovery (`GetServices`/`GetCapabilities`) need the typed
//! SOAP messages of `OVA1` to `OVA3`, not yet landed: they are not in this
//! crate yet (`docs/ROADMAP.md`, `OVB1`).
//!
//! `OVB2` is the `onvif://` source on top of it: [`spec`] reads the source text,
//! [`uri`] decides what becomes of the address a camera answers, [`driver`]
//! resolves at each run and [`source`] holds the two seams (`Resolver`,
//! `Delegate`) the session and the binary fill.
#![forbid(unsafe_code)]

pub mod choose;
pub mod driver;
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
pub mod http;
pub mod httpauth;
pub mod quirks;
pub mod source;
pub mod spec;
pub mod uri;
pub mod xaddr;

pub use http::{CONNECT_TIMEOUT, MAX_BODY_BYTES, MAX_IN_FLIGHT, Reply, SoapTransport, TOTAL_TIMEOUT};
pub use httpauth::{Credentials, HttpAuth};
pub use source::{Delegate, OnvifFactory, Resolved, Resolver};
pub use spec::{HostPolicy, OnvifTarget, ProfileKind, ResolveMode, Selector};
