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
#![forbid(unsafe_code)]

pub mod http;
pub mod httpauth;
pub mod xaddr;

pub use http::{CONNECT_TIMEOUT, MAX_BODY_BYTES, MAX_IN_FLIGHT, Reply, SoapTransport, TOTAL_TIMEOUT};
pub use httpauth::{Credentials, HttpAuth};
