//! The keys that open the servers to the network beyond a plain port
//! (D62): HTTPS (`api.tls_listen`, `tls_cert`, `tls_key`, go2rtc's), a Unix
//! socket (`api.unix_listen`, go2rtc's), a prefix (`api.base_path`,
//! go2rtc's), the proxies in front (`trusted_proxies`, MediaMTX's
//! `apiTrustedProxies` and `rtspTrustedProxies`), and RTSPS
//! (`rtsp.tls_listen` and its two, MediaMTX's `rtspsAddress`).
//!
//! The parser checks the shape of each key; the certificate and the key are
//! read when the server starts ([`TlsSettings::server`]), where an error
//! names the key at fault and never quotes either.

use std::fmt;

use oxrtc_net::{MAX_TRUSTED_PROXIES, ServerTls, TrustedProxies};
use serde_norway::Value;

use super::ConfigError;
use super::yaml::{optional, string_list};

/// Longest `api.base_path`, in bytes.
pub const MAX_BASE_PATH_BYTES: usize = 128;

/// `tls_listen`, `tls_cert` and `tls_key` of a section: HTTPS for the API,
/// RTSPS for the RTSP server. Each of the certificate and the key is PEM
/// text or the path of a file holding it, as go2rtc reads them.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct TlsSettings {
    /// Where to listen; none: no TLS listener.
    pub listen: Option<String>,
    /// The certificate chain (PEM or a path).
    pub cert: Option<String>,
    /// The private key (PEM or a path).
    pub key: Option<String>,
}

impl fmt::Debug for TlsSettings {
    /// Neither the certificate nor the key: the key is a secret, a path may
    /// name a user.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsSettings")
            .field("listen", &self.listen)
            .field("cert", &self.cert.as_ref().map(|_| "***"))
            .field("key", &self.key.as_ref().map(|_| "***"))
            .finish()
    }
}

impl TlsSettings {
    /// What the keys of `section` (`api`, `rtsp`) ask for, when there is a
    /// TLS listener: its certificate loaded, `alpn` offered. An error names
    /// the key at fault.
    pub fn server(&self, section: &str, alpn: &[&str]) -> Result<Option<ServerTls>, ConfigError> {
        let Some(_listen) = &self.listen else { return Ok(None) };
        let Some(cert) = &self.cert else {
            return Err(ConfigError::Invalid(format!("{section}.tls_cert is required with {section}.tls_listen")));
        };
        let Some(key) = &self.key else {
            return Err(ConfigError::Invalid(format!("{section}.tls_key is required with {section}.tls_listen")));
        };
        match ServerTls::load(cert, key, alpn) {
            Ok(tls) => Ok(Some(tls)),
            Err(error) => {
                let which = match &error {
                    e if e.is_key() => format!("{section}.tls_key"),
                    oxrtc_net::ServerTlsError::Mismatch(_) => format!("{section}.tls_cert and {section}.tls_key"),
                    _ => format!("{section}.tls_cert"),
                };
                Err(ConfigError::Invalid(format!("{which}: {error}")))
            }
        }
    }

    /// Warnings about what is set and cannot work.
    pub(super) fn warnings(&self, section: &str, warnings: &mut Vec<String>) {
        if self.listen.is_none() && (self.cert.is_some() || self.key.is_some()) {
            warnings.push(format!("{section}.tls_cert and {section}.tls_key are set without {section}.tls_listen: nothing is served over TLS"));
        }
    }
}

/// `api.base_path`: `/rtc`, as go2rtc's: an absolute path of segments of
/// `A-Z a-z 0-9 - . _ ~`, none empty, `.` or `..`, at most
/// [`MAX_BASE_PATH_BYTES`] bytes; a trailing `/` is dropped, `/` alone and
/// empty are no prefix.
pub fn base_path(value: &Value, path: &str) -> Result<String, ConfigError> {
    let Some(text) = optional(value, path)? else { return Ok(String::new()) };
    normalize_base_path(&text).map_err(|why| ConfigError::Invalid(format!("{path}: {why}")))
}

/// [`base_path`] of a text.
pub fn normalize_base_path(text: &str) -> Result<String, &'static str> {
    let text = text.trim();
    let text = text.strip_suffix('/').unwrap_or(text);
    if text.is_empty() {
        return Ok(String::new());
    }
    if text.len() > MAX_BASE_PATH_BYTES {
        return Err("longer than 128 bytes");
    }
    let Some(rest) = text.strip_prefix('/') else { return Err("must start with a /") };
    let fine = rest.split('/').all(|segment| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    });
    if fine { Ok(text.to_owned()) } else { Err("segments of letters, digits and - . _ ~ only, none empty") }
}

/// `trusted_proxies`: one address or network, or a list of them
/// (`192.168.1.5`, `10.0.0.0/8`, `fd00::/8`; MediaMTX's `apiTrustedProxies`).
pub fn trusted_proxies(value: &Value, path: &str) -> Result<TrustedProxies, ConfigError> {
    let entries = string_list(value, path)?;
    TrustedProxies::parse(&entries).map_err(|(at, why)| {
        let place = if at >= MAX_TRUSTED_PROXIES { path.to_owned() } else { format!("{path}[{at}]") };
        ConfigError::Invalid(format!("{place}: {why}"))
    })
}
