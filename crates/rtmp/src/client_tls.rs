//! The RTMP client's TLS policy (CLI2, D92): pure - it decides whether a
//! certificate is checked and which one, from the URL alone, and leaves the
//! handshake itself to [`oxrtc_net::Tls`] (CLI3's pull source, CLI4's push
//! driver dial it).
//!
//! The rule is not the same as `rtsps://` (D20, which never verifies unless
//! `#verify` is written): the real RTMP push destinations (YouTube, Twitch,
//! Telegram, Facebook) are public hosts with certificates from a real
//! authority, and the URL carries the secret stream key, so the default has
//! to be the safe one for a NAME. go2rtc's own dialer (`pkg/tcp/dial.go`)
//! verifies a DNS name and never an IP; `rtmpx` never verifies either way.
//! MediaMTX's RTMP source (`internal/staticsources/rtmp/source.go`) verifies
//! against the system roots unless `sourceFingerprint` pins the leaf - the
//! same shape as the three options below.
//!
//! | scheme   | host is a name          | host is an IP literal   |
//! |----------|--------------------------|--------------------------|
//! | `rtmp`   | no TLS                   | no TLS                  |
//! | `rtmps`  | verified (`#insecure` off)| not verified (`#verify` on)|
//! | `rtmpx`  | never verified           | never verified           |
//!
//! `#fingerprint=<sha256 hex>` pins the one certificate accepted (as
//! MediaMTX's `sourceFingerprint`) in place of either default, for either
//! kind of host, on `rtmps` only (`rtmpx` already takes any certificate, so
//! pinning one would say nothing).

use oxrtc_core::{Fingerprint, SpecError};

use crate::url::{RtmpScheme, RtmpUrl};

fn invalid(reason: impl Into<String>) -> SpecError {
    SpecError::Invalid(reason.into())
}

/// What a `rtmps://` or `rtmpx://` connection does about the server's
/// certificate; `rtmp://` runs no TLS at all, so this type never speaks for
/// it ([`RtmpUrl::tls_policy`] only builds one for a TLS scheme).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TlsPolicy {
    /// Checked against the trust store and the host name.
    verify: bool,
    /// The one certificate taken, in place of a check against the store.
    pin: Option<Fingerprint>,
}

impl TlsPolicy {
    /// Whether the certificate's chain and name are checked against the
    /// trust store (false when [`Self::pin`] is set: a pinned certificate is
    /// taken on its digest alone, as [`oxrtc_net::Tls::handshake_pinned`]
    /// does).
    pub fn verify(self) -> bool {
        self.verify && self.pin.is_none()
    }

    /// The certificate this connection accepts regardless of its issuer, if
    /// `#fingerprint=` named one.
    pub fn pin(self) -> Option<Fingerprint> {
        self.pin
    }
}

impl RtmpUrl {
    /// The TLS policy for this URL: `None` for a plain `rtmp://` (there is no
    /// TLS to decide about); `Some` for `rtmps://`/`rtmpx://`, built from the
    /// scheme, whether [`Self::host_is_ip`], and the `#verify`/`#insecure`/
    /// `#fingerprint` options (see the module's table).
    pub fn tls_policy(&self) -> Result<Option<TlsPolicy>, SpecError> {
        if !self.scheme().is_tls() {
            if self.spec().flag("verify") || self.spec().flag("insecure") || self.spec().fingerprint()?.is_some() {
                return Err(invalid("#verify, #insecure and #fingerprint are for rtmps:// and rtmpx:// URLs"));
            }
            return Ok(None);
        }
        let (verify_flag, insecure_flag) = (self.spec().flag("verify"), self.spec().flag("insecure"));
        if verify_flag && insecure_flag {
            return Err(invalid("#verify and #insecure contradict each other"));
        }
        let pin = self.spec().fingerprint()?;
        if pin.is_some() && (verify_flag || insecure_flag) {
            return Err(invalid("#fingerprint pins the certificate: it is not written with #verify or #insecure"));
        }
        if self.scheme() == RtmpScheme::TlsInsecure {
            if verify_flag {
                return Err(invalid("#verify has no effect on rtmpx:// (it never checks the certificate)"));
            }
            if pin.is_some() {
                return Err(invalid("#fingerprint has no effect on rtmpx:// (it never checks the certificate)"));
            }
            return Ok(Some(TlsPolicy { verify: false, pin: None }));
        }
        // rtmps://: a name is verified by default; an IP literal is not
        // (go2rtc's rule, carried here because a push destination given as a
        // bare IP is almost always a self-signed relay, not a public service).
        let default_verify = !self.host_is_ip();
        let verify = if pin.is_some() {
            false
        } else if verify_flag {
            true
        } else if insecure_flag {
            false
        } else {
            default_verify
        };
        Ok(Some(TlsPolicy { verify, pin }))
    }
}

#[cfg(test)]
#[path = "client_tls_tests.rs"]
mod tests;
