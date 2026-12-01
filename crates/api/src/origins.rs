//! Origins named in the configuration (D59): the pages of other origins
//! `api.origin` lets read the API, open `/api/ws` and change the server, and
//! the sites `api.frame_ancestors` lets frame the web interface's pages.
//!
//! An origin is `scheme://host[:port]` as a browser writes it in `Origin`
//! (RFC 6454): no path, no user, no query, no fragment; a port left out is
//! the scheme's default (80 for `http`, 443 for `https`). `*.` before the
//! host names it and every name under it, as MediaMTX 1.21.3 reads its
//! `apiAllowOrigins` (measured: `https://*.example.org` echoes
//! `https://example.org` and `https://a.b.example.org`, not
//! `https://a.example.org:8443` nor `https://xexample.org`). A host of
//! `*` alone is any host; a `*` within a name of the host stands for any
//! characters of that name only (`http://192.168.1.*:8123`,
//! `http://cam*.lan`), where MediaMTX's stands for any characters, dots
//! included, so that its `192.168.1.*` also takes `192.168.1.evil.com`
//! (measured, ORIGINS review). A host name may hold `_` (a container's
//! name), which a browser sends in `Origin` and MediaMTX takes. Every origin
//! is checked when the file is read; a key lists [`MAX_ORIGINS`] at most,
//! each [`MAX_ORIGIN_BYTES`] long at most.

use std::fmt;
use std::sync::Arc;

use axum::http::{HeaderMap, HeaderValue, header};

/// Most origins one key lists.
pub const MAX_ORIGINS: usize = 32;
/// Longest origin, in bytes.
pub const MAX_ORIGIN_BYTES: usize = 300;

/// What a key's entry must be.
pub(crate) const EXPECTED: &str =
    "an origin scheme://host[:port] (no path, user, query or fragment; * only in the host)";

/// What a frame list's host must be besides.
const NAMEABLE: &str = "a host a policy can name: letters, digits and '-', *. only before it or * alone for any host,                         no IPv6 address";

/// One origin of the configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// Lower case.
    scheme: String,
    /// Lower case, without the `*.`; an IPv6 address within its brackets;
    /// `*` (any host), or names holding `*`, in an entry of the file.
    host: String,
    /// The port written, if any.
    port: Option<u16>,
    /// Written `*.<host>`: the host and every name under it.
    subdomains: bool,
}

impl Origin {
    /// An origin of the configuration (`*` allowed in the host).
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        read(text, true)
    }

    /// The origin a request's `Origin` header names, if it names one
    /// (`null`, a path or a wildcard are none).
    fn of_page(value: &HeaderValue) -> Option<Self> {
        read(value.to_str().ok()?, false).ok()
    }

    /// Whether its host is an IPv6 address (which a Content-Security-Policy
    /// cannot name).
    pub fn is_ipv6(&self) -> bool {
        self.host.starts_with('[')
    }

    fn effective_port(&self) -> Option<u16> {
        self.port.or_else(|| default_port(&self.scheme))
    }

    /// Whether a policy's source can name it (`frame-ancestors`): letters,
    /// digits and `-` in its names, `*.` before them or `*` alone (headless
    /// Edge 158 ignores a source of `http://cam*.lan` or
    /// `http://home_assistant`, measured), no IPv6 address.
    fn nameable(&self) -> bool {
        (self.host == "*" && !self.subdomains)
            || (!self.is_ipv6() && self.host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')))
    }

    /// Whether the page origin `page` is this one: the same scheme and port,
    /// and the host name by name from the last one, `*` within a name
    /// matching within it; `*.` lets more names stand before.
    pub(crate) fn takes(&self, page: &Origin) -> bool {
        if self.scheme != page.scheme || self.effective_port() != page.effective_port() {
            return false;
        }
        if self.host == "*" || page.host == self.host {
            return true;
        }
        if self.is_ipv6() || page.is_ipv6() {
            return false;
        }
        let (wanted, given) = (self.host.split('.').count(), page.host.split('.').count());
        if given < wanted || (given > wanted && !self.subdomains) {
            return false;
        }
        self.host
            .rsplit('.')
            .zip(page.host.rsplit('.'))
            .all(|(pattern, name)| glob(pattern.as_bytes(), name.as_bytes()))
    }

    /// Itself without the wildcard, when it has one.
    fn base(&self) -> Option<Origin> {
        self.subdomains.then(|| Origin { subdomains: false, ..self.clone() })
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let wildcard = if self.subdomains { "*." } else { "" };
        write!(f, "{}://{wildcard}{}", self.scheme, self.host)?;
        match self.port {
            Some(port) => write!(f, ":{port}"),
            None => Ok(()),
        }
    }
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        _ => None,
    }
}

/// Whether `name` is `pattern`, each `*` of which stands for any bytes
/// (none included). Linear in their lengths but for the backtracking to the
/// last `*`; both are one name of a host, 63 bytes at most.
fn glob(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(c) if Some(c) == name.get(n) => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    p = at + 1;
                    n = from + 1;
                    star = Some((at, from + 1));
                }
                None => return false,
            },
        }
    }
    pattern.get(p..).is_some_and(|rest| rest.iter().all(|b| *b == b'*'))
}

fn read(text: &str, wildcard: bool) -> Result<Origin, &'static str> {
    if text.len() > MAX_ORIGIN_BYTES {
        return Err("an origin of at most 300 bytes");
    }
    let (scheme, authority) = text.split_once("://").ok_or(EXPECTED)?;
    let mut bytes = scheme.bytes();
    let scheme_ok = bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    if !scheme_ok {
        return Err(EXPECTED);
    }
    let (host, port) = split_port(authority).ok_or(EXPECTED)?;
    let (subdomains, host) = match host.strip_prefix("*.") {
        Some(under) if wildcard => (true, under),
        Some(_) => return Err(EXPECTED),
        None => (false, host),
    };
    if !valid_host(host, wildcard) || (subdomains && host.starts_with('[')) {
        return Err(EXPECTED);
    }
    Ok(Origin { scheme: scheme.to_ascii_lowercase(), host: host.to_ascii_lowercase(), port, subdomains })
}

/// `host[:port]` or `[v6][:port]` into its host and port (1 to 65535).
fn split_port(authority: &str) -> Option<(&str, Option<u16>)> {
    let (host, port) = if authority.starts_with('[') {
        let end = authority.find(']')?;
        let (host, rest) = authority.split_at_checked(end.checked_add(1)?)?;
        if rest.is_empty() { (host, None) } else { (host, Some(rest.strip_prefix(':')?)) }
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    let port = match port {
        None => None,
        Some(digits) => {
            if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(digits.parse::<u16>().ok().filter(|p| *p != 0)?)
        }
    };
    Some((host, port))
}

/// A host name (letters, digits, `-` and `_` in names of 1 to 63), an
/// IPv4 address, or an IPv6 address in brackets; with `wildcard`, `*` in its
/// names too.
fn valid_host(host: &str, wildcard: bool) -> bool {
    if let Some(inner) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return inner.contains(':') && inner.bytes().all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.'));
    }
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || (wildcard && b == b'*'))
        })
}

/// The entries of a list key, checked: at most [`MAX_ORIGINS`], each an
/// origin. `Ok(None)` when one entry is `*`.
fn origins<'a>(entries: impl IntoIterator<Item = &'a str>) -> Result<Option<Arc<[Origin]>>, (usize, &'static str)> {
    let mut out = Vec::new();
    let mut any = false;
    for (at, entry) in entries.into_iter().enumerate() {
        if at >= MAX_ORIGINS {
            return Err((at, "at most 32 origins"));
        }
        match entry.trim() {
            "*" => any = true,
            entry => out.push(Origin::parse(entry).map_err(|why| (at, why))?),
        }
    }
    Ok(if any { None } else { Some(out.into()) })
}

/// Which pages may open a socket, change the server and read the API from
/// another origin (`api.origin`). A request with no `Origin` is not a
/// browser page's, and is always taken: what protects the API from other
/// programs is its credential.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OriginPolicy {
    /// A page of the request's own `Host`; when that `Host` names no port
    /// (a proxy passing its host name on), a page of that host on any port
    /// (go2rtc's default, measured on 1.9.15).
    #[default]
    SameHost,
    /// Any page (`api.origin: "*"`).
    Any,
    /// A page whose host and port are the request's `Host` (a value of
    /// `api.origin` that names no origin, as go2rtc then leaves the check to
    /// its library).
    SameHostAndPort,
    /// A page of the request's own `Host` as [`OriginPolicy::SameHost`], or
    /// of one of these origins (a list, or a single origin, D59): each gets
    /// what `*` gives every page, its own origin echoed.
    Listed(Arc<[Origin]>),
}

impl OriginPolicy {
    /// A single value of `api.origin`: empty, the default; `*`, any page; an
    /// origin (`scheme://...`), that origin listed; anything else, go2rtc's
    /// exact host and port.
    pub fn from_scalar(value: &str) -> Result<Self, &'static str> {
        match value.trim() {
            "" => Ok(Self::SameHost),
            "*" => Ok(Self::Any),
            origin if origin.contains("://") => Ok(Self::Listed(vec![Origin::parse(origin)?].into())),
            _ => Ok(Self::SameHostAndPort),
        }
    }

    /// A list of `api.origin`: its origins listed (`*` among them: any page;
    /// none: the default). The error names the entry's index.
    pub fn from_list<'a>(entries: impl IntoIterator<Item = &'a str>) -> Result<Self, (usize, &'static str)> {
        Ok(match origins(entries)? {
            None => Self::Any,
            Some(listed) if listed.is_empty() => Self::SameHost,
            Some(listed) => Self::Listed(listed),
        })
    }

    /// The request's `Origin` when this policy lists it: the value a CORS
    /// answer echoes.
    pub(crate) fn listed<'h>(&self, headers: &'h HeaderMap) -> Option<&'h HeaderValue> {
        let Self::Listed(origins) = self else { return None };
        let value = headers.get(header::ORIGIN)?;
        let page = Origin::of_page(value)?;
        origins.iter().any(|o| o.takes(&page)).then_some(value)
    }

    /// Whether a request with these headers comes from an allowed page.
    pub fn allows(&self, headers: &HeaderMap) -> bool {
        let Some(origin) = headers.get(header::ORIGIN) else { return true };
        if *self == Self::Any || self.listed(headers).is_some() {
            return true;
        }
        let (Ok(origin), Some(Ok(host))) = (origin.to_str(), headers.get(header::HOST).map(|h| h.to_str())) else {
            return false;
        };
        // `scheme://host[:port]`, nothing after it (RFC 6454).
        let Some((_, authority)) = origin.split_once("://") else { return false };
        if authority.contains(['/', '@', '?', '#']) {
            return false;
        }
        if authority.eq_ignore_ascii_case(host) {
            return true;
        }
        // go2rtc's default leaves the page's port out only when the
        // request's `Host` names none: a proxy that passes its own host name
        // on. A `Host` with a port is that server's origin, and a page of
        // another port is another program's.
        matches!(self, Self::SameHost | Self::Listed(_))
            && without_port(host) == host
            && without_port(authority).eq_ignore_ascii_case(host)
    }
}

/// `host[:port]` or `[v6][:port]` without its port (the brackets kept).
fn without_port(authority: &str) -> &str {
    if authority.starts_with('[') {
        return authority.find(']').and_then(|end| authority.get(..=end)).unwrap_or(authority);
    }
    authority.rsplit_once(':').map_or(authority, |(host, _)| host)
}

/// Which sites may frame the web interface's pages (`api.frame_ancestors`,
/// D59): the Content-Security-Policy's `frame-ancestors`. go2rtc 1.9.15 and
/// MediaMTX 1.21.3 send neither it nor `X-Frame-Options`, so any site
/// frames their pages (measured).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Framing {
    /// This server's own pages only (`'self'`, the default).
    #[default]
    SelfOnly,
    /// Its own pages and these origins'.
    Listed(Arc<[Origin]>),
    /// Any site (`"*"`, what go2rtc and MediaMTX allow always).
    Any,
}

impl Framing {
    /// A list of `api.frame_ancestors` (`*` among them: any site; none: the
    /// default). A Content-Security-Policy cannot name an IPv6 address, a
    /// host name with `_`, nor a `*` but before the host or as the host.
    pub fn from_list<'a>(entries: impl IntoIterator<Item = &'a str>) -> Result<Self, (usize, &'static str)> {
        Ok(match origins(entries)? {
            None => Self::Any,
            Some(listed) if listed.is_empty() => Self::SelfOnly,
            Some(listed) => {
                if let Some(at) = listed.iter().position(|origin| !origin.nameable()) {
                    return Err((at, NAMEABLE));
                }
                Self::Listed(listed)
            }
        })
    }

    /// The policy's directive. `*.<host>` matches only the names under the
    /// host in a policy, so the host itself is named beside it.
    pub(crate) fn directive(&self) -> String {
        let mut out = String::from("frame-ancestors");
        match self {
            Self::Any => out.push_str(" *"),
            Self::SelfOnly => out.push_str(" 'self'"),
            Self::Listed(origins) => {
                out.push_str(" 'self'");
                for origin in origins.iter() {
                    out.push(' ');
                    out.push_str(&origin.to_string());
                    if let Some(base) = origin.base() {
                        out.push(' ');
                        out.push_str(&base.to_string());
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "origins_tests.rs"]
mod tests;
