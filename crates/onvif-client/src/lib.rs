//! ONVIF device client for oxrtc (GAP F18, stream B, `OVB1`): the
//! camera-facing SOAP session that `onvif://` and the control API (`OVB2` to
//! `OVB6`) are built on.
//!
//! This step lands the transport only: [`http`] sends one SOAP envelope at a
//! time to a device over a reused HTTP(S) connection, with the deadlines, the
//! answer cap and the redirect policy a hostile camera must be held to
//! (`THREAT_MODEL.md`). The authentication ladder (`GetSystemDateAndTime`,
//! WS-Security `PasswordDigest`, HTTP Digest/Basic, `PasswordText`) and
//! service discovery (`GetServices`/`GetCapabilities`) need the typed SOAP
//! messages of `OVA1` to `OVA3`, not yet landed: they are not in this crate
//! yet (`docs/ROADMAP.md`, `OVB1`).
#![forbid(unsafe_code)]

pub mod http;

pub use http::{CONNECT_TIMEOUT, MAX_BODY_BYTES, MAX_IN_FLIGHT, SoapTransport, TOTAL_TIMEOUT};
