//! What a camera's stream address becomes before oxrtc connects to it (`OVB2`).
//!
//! The camera chooses this text, and a compromised or mistaken one can aim
//! oxrtc anywhere: at another host of the LAN, at a cloud metadata address,
//! at a `file:` path. The rule here is the one [`crate::xaddr`] applies to a
//! service address, with what `OVB3` adds (the addresses the device's name
//! resolves to, `#host=keep`, `#host=<name>`):
//!
//! - only `rtsp`, `rtsps`, `http` and `https` are followed;
//! - the host must be the host the user wrote, or an address the session
//!   reached the device at ([`Resolved::device_addrs`]: a camera addressed
//!   by name that answers its own IP is the same camera); any other is
//!   replaced by the user's, the port and the path kept (a camera that
//!   streams from another port is common, one that streams from another host
//!   is a box the user names with `#host=<name>`, or trusts with
//!   `#host=keep`, the camera's own host followed as go2rtc does for every
//!   camera);
//! - the camera's own user information is dropped and the user's credential
//!   is put in its place, which is what go2rtc's `GetURI` does when the
//!   address carries none, and only ever for the host the user wrote;
//! - an address longer than [`MAX_URI_LEN`] bytes or holding a control
//!   character is refused.
//!
//! The fragments of the `onvif://` source are passed on as go2rtc passes
//! them (`rawURL[i:]`), except `#profile` and `#resolve`, and `#verify` and
//! `#insecure` only to a scheme that has a certificate to check.

use std::net::IpAddr;

use oxrtc_core::{SourceError, SourceSpec};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use url::Url;

use crate::source::Resolved;
use crate::spec::{HostPolicy, OnvifTarget};

/// What is escaped in the user and the password put in an address: everything
/// but the unreserved characters of RFC 3986, so that `%` is escaped too.
const USERINFO: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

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

/// The IP address `host` is, whatever its spelling (an IPv4 address written
/// as IPv4-mapped IPv6 is the IPv4 one). `rtsp` is not a special scheme to
/// the url crate, so its host is opaque text: only plain forms are read, and
/// anything odder (`0x7f.1`, `2130706433`) is not an address here, which is
/// the conservative answer: it is replaced.
fn canonical(host: &str) -> Option<IpAddr> {
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    bare.parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
}

/// Turns the address the camera answered (`GetStreamUri` or `GetSnapshotUri`)
/// into the source to run for `target`.
///
/// # Errors
/// [`SourceError::Protocol`] when the address is not one that may be followed.
pub fn finish(target: &OnvifTarget, answer: &Resolved) -> Result<Finished, SourceError> {
    let answered = answer.uri.trim();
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
    let host_replaced = match &target.host {
        HostPolicy::Keep => false,
        HostPolicy::Named(name) => {
            let replaced = !named.eq_ignore_ascii_case(name);
            if replaced {
                url.set_host(Some(name)).map_err(|_| refuse("cannot be placed on the host the source names"))?;
            }
            replaced
        }
        HostPolicy::Device => {
            // `rtsp` is not a special scheme to the url crate: its host keeps the
            // case it was written in, where the device's (an `http` host) is lower case.
            let same = named.eq_ignore_ascii_case(own)
                || canonical(named)
                    .is_some_and(|ip| answer.device_addrs.iter().any(|known| known.to_canonical() == ip));
            if !same {
                url.set_host(Some(own)).map_err(|_| refuse("cannot be placed on the device"))?;
            }
            !same
        }
    };
    // `set_username` and `set_password` fail only for a URL with no host.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_fragment(None);
    if let Some(credentials) = target.credentials() {
        // Escaped here, not left to the URL crate: it leaves a bare `%` as it is, so
        // a password `pa%41ss` would reach the stream's driver, which decodes the
        // user information, as `paAss`.
        let _ = url.set_username(&utf8_percent_encode(credentials.user(), USERINFO).to_string());
        let _ = url.set_password(Some(&utf8_percent_encode(credentials.password(), USERINFO).to_string()));
    }
    let tls = matches!(url.scheme(), "rtsps" | "https");
    let rtsp = matches!(url.scheme(), "rtsp" | "rtsps");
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
    // A Profile T camera that offers an audio output: what the user wrote wins.
    if answer.backchannel && rtsp && !target.forwarded().iter().any(|(key, _)| key == "backchannel") {
        text.push_str("#backchannel");
    }
    let spec = SourceSpec::parse(&text).map_err(|_| refuse("makes a source that is not usable"))?;
    Ok(Finished { spec, host_replaced })
}

#[cfg(test)]
#[path = "uri_tests.rs"]
mod tests;
