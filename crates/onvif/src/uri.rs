//! The little URI surgery ONVIF needs (F18 OVA3). A camera answers
//! `GetServices`, `GetCapabilities` and `GetStreamUri` with addresses it
//! believes in: `0.0.0.0`, its own private address while reached through a
//! forwarded port, `127.0.0.1`. A client that wants to use them replaces the
//! host with the one it reached the camera by, keeping the port, the path
//! and any credentials; the policy of when to do so (OVB3) is the caller's,
//! the parts are here.

use std::net::{Ipv4Addr, Ipv6Addr};

/// A URI cut at its authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UriParts<'a> {
    /// `http`, `rtsp`...
    pub scheme: &'a str,
    /// `user:password` before the `@`, when there is one.
    pub userinfo: Option<&'a str>,
    /// The host, without the brackets of an IPv6 literal.
    pub host: &'a str,
    /// The port, when written.
    pub port: Option<&'a str>,
    /// The path, query and fragment, from the first `/`, `?` or `#`.
    pub rest: &'a str,
}

/// Cuts `uri` at its authority; `None` when it has no `scheme://`.
pub fn split(uri: &str) -> Option<UriParts<'_>> {
    let (scheme, after) = uri.split_once("://")?;
    if scheme.is_empty() {
        return None;
    }
    let end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let (authority, rest) = after.split_at(end);
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    let (host, port) = if let Some(inner) = hostport.strip_prefix('[') {
        let (h, tail) = inner.split_once(']')?;
        (h, tail.strip_prefix(':'))
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (hostport, None),
        }
    };
    if host.is_empty() {
        return None;
    }
    Some(UriParts { scheme, userinfo, host, port: port.filter(|p| !p.is_empty()), rest })
}

impl UriParts<'_> {
    /// The URI again, with `host` in place of the one it had.
    pub fn with_host(&self, host: &str) -> String {
        let mut out = String::with_capacity(self.rest.len() + host.len() + 32);
        out.push_str(self.scheme);
        out.push_str("://");
        if let Some(u) = self.userinfo {
            out.push_str(u);
            out.push('@');
        }
        if host.contains(':') && !host.starts_with('[') {
            out.push('[');
            out.push_str(host);
            out.push(']');
        } else {
            out.push_str(host);
        }
        if let Some(p) = self.port {
            out.push(':');
            out.push_str(p);
        }
        out.push_str(self.rest);
        out
    }
}

/// `uri` with its host replaced by `host`; `uri` unchanged when it does not
/// parse.
pub fn with_host(uri: &str, host: &str) -> String {
    split(uri).map_or_else(|| uri.to_string(), |p| p.with_host(host))
}

/// The host of `uri`, when it has one.
pub fn host_of(uri: &str) -> Option<&str> {
    split(uri).map(|p| p.host)
}

/// Whether `host` is an address no other machine can reach: this machine
/// under any spelling the C library's resolver reads (`127.1`, `0x7f.0.0.1`,
/// `2130706433`, `::ffff:127.0.0.1`, `localhost.`, `x.localhost`), the
/// unspecified address, or the `0.0.0.0/8` block. A name that is not one of
/// these is not unreachable by this test; a caller that must keep a camera
/// from steering the server to a local service rebases every host but the one
/// the user wrote (`oxrtc-onvif-client`'s `xaddr::rebase` does).
pub fn is_unreachable_host(host: &str) -> bool {
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    let name = bare.trim_end_matches('.').to_ascii_lowercase();
    if name == "localhost" || name.ends_with(".localhost") {
        return true;
    }
    if let Ok(v6) = name.parse::<Ipv6Addr>() {
        return match v6.to_ipv4_mapped() {
            Some(v4) => is_this_machine(v4),
            None => v6.is_unspecified() || v6.is_loopback(),
        };
    }
    inet_aton(&name).is_some_and(is_this_machine)
}

/// Loopback, the unspecified address and the rest of `0.0.0.0/8`.
fn is_this_machine(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.octets().first() == Some(&0)
}

/// An IPv4 address as the C library's `inet_aton` reads it: one to four
/// parts, each decimal, octal (leading 0) or hexadecimal (0x), the last
/// filling the bytes left.
fn inet_aton(text: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() > 4 {
        return None;
    }
    let mut numbers = Vec::with_capacity(parts.len());
    for part in &parts {
        let (digits, radix) = match part.strip_prefix("0x") {
            Some(hex) => (hex, 16),
            None if part.len() > 1 && part.starts_with('0') => (part.get(1..)?, 8),
            None => (*part, 10),
        };
        if digits.is_empty() && radix == 16 {
            return None;
        }
        numbers.push(u64::from_str_radix(digits, radix).ok()?);
    }
    let (last, leading) = numbers.split_last()?;
    let room = 8 * (5 - u32::try_from(numbers.len()).ok()?);
    if leading.iter().any(|n| *n > 255) || *last >= 1u64 << room {
        return None;
    }
    let mut value = *last;
    for (i, n) in leading.iter().enumerate() {
        value |= n << (24 - 8 * u32::try_from(i).ok()?);
    }
    u32::try_from(value).ok().map(Ipv4Addr::from)
}

/// Whether `host` is a private IPv4 address (RFC 1918) or link-local.
pub fn is_private_host(host: &str) -> bool {
    host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_private() || ip.is_link_local())
}

#[cfg(test)]
#[path = "uri_tests.rs"]
mod tests;
