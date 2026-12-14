//! A session's typed configuration. Parsing `tapo://`, `vigi://` and their
//! query string into this shape is tpl2's job, the day they become
//! registered schemes (`docs/SOURCES.md`); a caller of this crate builds it
//! directly until then.

use std::time::Duration;

/// Longest the stall timeout `#timeout=N` may ask for, seconds: the same
/// range every other oxrtc source clamps to.
pub const MAX_STALL_TIMEOUT_SECS: u64 = 3600;

/// Default port of a Tapo or Vigi camera's stream service.
pub const DEFAULT_PORT: u16 = 8800;

/// Which camera family a session speaks to: the admin-password derivation
/// and the Key-Exchange username differ (`digest::auth_credentials`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brand {
    /// Tapo: `tapo://<cloud-password>@host` or `tapo://admin:<HASH>@host`.
    Tapo,
    /// Vigi: `vigi://admin:<password>@host`, admin only.
    Vigi,
}

/// `HD` (channel's main resolution) or `VGA` (the substream): `?subtype=0|1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subtype {
    /// `?subtype=0` or absent.
    Hd,
    /// `?subtype=1`.
    Vga,
}

impl Subtype {
    /// The JSON request's `resolutions` value.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Hd => "HD",
            Self::Vga => "VGA",
        }
    }
}

/// What a session dials and asks for.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// The camera's address.
    pub host: String,
    /// `8800` unless the source names another port.
    pub port: u16,
    /// Which family: governs how `username`/`password` become the Digest
    /// and Key-Exchange credentials.
    pub brand: Brand,
    /// The URL's user information, before any derivation: the cloud
    /// password (Tapo, user part only), `admin` plus a pre-hashed password
    /// (Tapo), or `admin` plus the plain password (Vigi).
    pub username: String,
    /// See `username`. Empty for the Tapo cloud-password form.
    pub password: String,
    /// `?channel=`, default `0`: which sensor of a multi-channel hub.
    pub channel: u8,
    /// `?subtype=`, default [`Subtype::Hd`].
    pub subtype: Subtype,
    /// `?deviceId=`: a hub's child device, absent for a single camera.
    pub device_id: Option<String>,
    /// `#timeout=N`, clamped to `1..=MAX_STALL_TIMEOUT_SECS`: how long a
    /// connect or a read may take before the source gives up.
    pub timeout: Duration,
}

impl SessionConfig {
    /// A session to `host` on the default port, asking for the main channel
    /// at full resolution within 15 s, as every other oxrtc source defaults.
    #[must_use]
    pub fn new(
        host: impl Into<String>,
        brand: Brand,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self {
            host: host.into(),
            port: DEFAULT_PORT,
            brand,
            username: username.into(),
            password: password.into(),
            channel: 0,
            subtype: Subtype::Hd,
            device_id: None,
            timeout: Duration::from_secs(15),
        }
    }
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
