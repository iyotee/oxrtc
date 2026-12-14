//! What a camera's stream address becomes before oxrtc connects to it (`OVB2`).
//!
//! The camera chooses this text, and a compromised or mistaken one can aim
//! oxrtc anywhere: at another host of the LAN, at a cloud metadata address,
//! at a `file:` path. The rule here is the one [`crate::xaddr`] applies to a
//! service address, and it is the floor `OVB3` builds on (a name that
//! resolves to the device's address, `#host=keep`, `#host=<name>`):
//!
//! - only `rtsp`, `rtsps`, `http` and `https` are followed;
//! - the host must be the host the user wrote; any other is replaced by it,
//!   the port and the path kept (a camera that streams from another port is
//!   common, one that streams from another host is a box the user must name);
//! - the camera's own user information is dropped and the user's credential
//!   is put in its place, which is what go2rtc's `GetURI` does when the
//!   address carries none, and only ever for the host the user wrote;
//! - an address longer than [`MAX_URI_LEN`] bytes or holding a control
//!   character is refused.
//!
//! The fragments of the `onvif://` source are passed on as go2rtc passes
//! them (`rawURL[i:]`), except `#profile` and `#resolve`, and `#verify` and
//! `#insecure` only to a scheme that has a certificate to check.

use oxrtc_core::{SourceError, SourceSpec};
use url::Url;

use crate::spec::OnvifTarget;

/// The longest stream address accepted from a camera, in bytes.
pub const MAX_URI_LEN: usize = 2048;

/// A stream address ready to hand to a driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// The source to build, with the user's credential and the passed-on fragments.
    pub spec: SourceSpec,
    /// Whether the camera named another host and it was replaced.
    pub host_replaced: bool,
}

fn refuse(why: &str) -> SourceError {
    // Never the address itself: a hostile camera chooses its text.
    SourceError::Protocol(format!("the camera's stream address {why}"))
}

/// Turns the address the camera answered (`GetStreamUri` or `GetSnapshotUri`)
/// into the source to run for `target`.
///
/// # Errors
/// [`SourceError::Protocol`] when the address is not one that may be followed.
pub fn finish(target: &OnvifTarget, answered: &str) -> Result<Finished, SourceError> {
    let answered = answered.trim();
    if answered.is_empty() {
        return Err(refuse("is empty"));
    }
    if answered.len() > MAX_URI_LEN {
        return Err(refuse("is too long"));
    }
    if answered.chars().any(char::is_control) {
        return Err(refuse("holds a control character"));
    }
    let mut url = Url::parse(answered).map_err(|_| refuse("is not a URL"))?;
    if !matches!(url.scheme(), "rtsp" | "rtsps" | "http" | "https") {
        return Err(refuse("is not rtsp, rtsps, http or https"));
    }
    let device = target.device_url();
    let own = device.host_str().filter(|h| !h.is_empty()).ok_or_else(|| refuse("cannot be placed on the device"))?;
    let named = url.host_str().filter(|h| !h.is_empty()).ok_or_else(|| refuse("names no host"))?;
    // `rtsp` is not a special scheme to the url crate: its host keeps the
    // case it was written in, where the device's (an `http` host) is lower case.
    let host_replaced = !named.eq_ignore_ascii_case(own);
    if host_replaced {
        url.set_host(Some(own)).map_err(|_| refuse("cannot be placed on the device"))?;
    }
    // `set_username` and `set_password` fail only for a URL with no host.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_fragment(None);
    if let Some(credentials) = target.credentials() {
        let _ = url.set_username(credentials.user());
        let _ = url.set_password(Some(credentials.password()));
    }
    let tls = matches!(url.scheme(), "rtsps" | "https");
    let mut text = url.to_string();
    for (key, value) in target.forwarded() {
        if matches!(key.as_str(), "verify" | "insecure") && !tls {
            continue;
        }
        text.push('#');
        text.push_str(key);
        if !value.is_empty() {
            text.push('=');
            text.push_str(value);
        }
    }
    let spec = SourceSpec::parse(&text).map_err(|_| refuse("makes a source that is not usable"))?;
    Ok(Finished { spec, host_replaced })
}

#[cfg(test)]
#[path = "uri_tests.rs"]
mod tests;
