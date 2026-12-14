//! A bounded cookie jar for a vendor REST client: `Set-Cookie` response
//! headers parsed to a simplified RFC 6265 (no public-suffix list — every
//! vendor host here is one the operator's `vendors.<name>.base_url` or the
//! vendor's own fixed constant names, never a page an arbitrary third party
//! runs), stored against the request's URL and replayed only where RFC 6265
//! says a cookie may travel: a host that `Domain` covers (or, with no
//! `Domain`, the exact host that set it) and a path the cookie's `Path`
//! covers, over `https` alone when `Secure` was set.
//!
//! Bounded so that a vendor's cloud cannot grow the jar without limit:
//! [`MAX_COOKIES`] entries, each at most [`MAX_COOKIE_BYTES`] (name, value
//! and the attributes read together); past either bound the oldest cookie is
//! dropped first. `Expires` is read when it parses as an HTTP date
//! ([`httpdate`], already in the graph through `hyper`); an attribute this
//! parser does not accept is dropped (not kept, not a session cookie) so that
//! an unreadable expiry never outlives the jar's own bound by lasting
//! forever. `Max-Age` wins when both are present, as RFC 6265 ยง5.3 says.

use std::time::{Duration, SystemTime};

use url::Url;

/// Cookies a jar holds at once.
pub const MAX_COOKIES: usize = 64;
/// Largest cookie accepted (name, value and attributes, as the header wrote
/// them): a `Set-Cookie` line longer than this is dropped whole.
pub const MAX_COOKIE_BYTES: usize = 4096;

/// One stored cookie.
#[derive(Debug, Clone)]
struct Cookie {
    name: String,
    value: String,
    /// The host it was set for; `host_only` says whether a subdomain of it
    /// also matches (RFC 6265 ยง5.1.3).
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
    /// `None`: a session cookie, kept for the jar's lifetime (there is no
    /// session to end it on: a vendor client runs for as long as the source
    /// does, nothing shorter to call "the session").
    expires: Option<SystemTime>,
}

/// A `Set-Cookie` header's value, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub name: String,
    pub value: String,
    pub domain: Option<String>,
    pub path: Option<String>,
    pub secure: bool,
    pub max_age: Option<i64>,
    pub expires: Option<String>,
}

/// `line` (the bytes after `Set-Cookie:`) split into its `name=value` and
/// attributes, by `;`. `None` when there is no `=` before the first `;` (no
/// name), the line is empty, or it is longer than [`MAX_COOKIE_BYTES`].
pub(crate) fn parse(line: &str) -> Option<Parsed> {
    if line.len() > MAX_COOKIE_BYTES || line.is_empty() {
        return None;
    }
    let mut parts = line.split(';');
    let (name, value) = parts.next()?.trim().split_once('=')?;
    let (name, value) = (name.trim(), value.trim());
    if name.is_empty() {
        return None;
    }
    let mut parsed = Parsed {
        name: name.to_owned(),
        value: value.trim_matches('"').to_owned(),
        domain: None,
        path: None,
        secure: false,
        max_age: None,
        expires: None,
    };
    for attr in parts {
        let attr = attr.trim();
        let (key, val) = attr.split_once('=').map_or((attr, ""), |(k, v)| (k.trim(), v.trim()));
        match key.to_ascii_lowercase().as_str() {
            "domain" => {
                parsed.domain = Some(val.trim_start_matches('.').to_ascii_lowercase()).filter(|d| !d.is_empty())
            }
            "path" if val.starts_with('/') => parsed.path = Some(val.to_owned()),
            "secure" => parsed.secure = true,
            "max-age" => parsed.max_age = val.parse().ok(),
            "expires" => parsed.expires = Some(val.to_owned()),
            // HttpOnly, SameSite and anything unknown: not read, not an error.
            _ => {}
        }
    }
    Some(parsed)
}

/// The default `Path` (RFC 6265 ยง5.1.4) when the header named none: the
/// request's directory, or `/` when it has none.
fn default_path(request_path: &str) -> String {
    match request_path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(at) => request_path[..at].to_owned(),
    }
}

fn path_matches(cookie_path: &str, request_path: &str) -> bool {
    request_path == cookie_path
        || (request_path.starts_with(cookie_path)
            && (cookie_path.ends_with('/') || request_path[cookie_path.len()..].starts_with('/')))
}

/// Whether `domain` (lower-case, no leading dot) is `host`'s own name or one
/// of `host`'s parent domains the way `Domain` extends a cookie: equal, or a
/// suffix that starts right after a `.`.
fn domain_matches(domain: &str, host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == domain || host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.'))
}

/// A bounded set of cookies, scoped the way RFC 6265 scopes them.
#[derive(Debug, Default)]
pub struct CookieJar {
    cookies: Vec<Cookie>,
}

impl CookieJar {
    /// An empty jar.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores one `Set-Cookie` header's value, as seen answering a request to
    /// `url`. Refuses silently (RFC 6265 ยง5.3's "ignore the cookie entirely")
    /// a `Domain` that is not `url`'s host or one of its parents, so that a
    /// server answering for `a.example` never sets a cookie for `other.com`.
    /// A `Max-Age` of zero or a past `Expires` removes any cookie of the same
    /// name, domain and path instead of storing it.
    pub fn store(&mut self, url: &Url, set_cookie: &str, now: SystemTime) {
        let Some(parsed) = parse(set_cookie) else { return };
        let Some(host) = url.host_str() else { return };
        let host_only = parsed.domain.is_none();
        let domain = parsed.domain.unwrap_or_else(|| host.to_ascii_lowercase());
        if !host_only && !domain_matches(&domain, host) {
            return;
        }
        let path = parsed.path.unwrap_or_else(|| default_path(url.path()));
        let expires = match parsed.max_age {
            Some(seconds) if seconds <= 0 => Some(now), // Expired now: removed below, nothing stored.
            Some(seconds) => Some(now + Duration::from_secs(seconds.unsigned_abs().min(400 * 24 * 3600))),
            // `httpdate` accepts RFC 1123, RFC 850 and asctime: the three
            // `Expires` is written in across the vendors this crate serves.
            None => parsed.expires.as_deref().and_then(|e| httpdate::parse_http_date(e).ok()),
        };
        self.cookies.retain(|c| !(c.name == parsed.name && c.domain == domain && c.path == path));
        if expires.is_some_and(|e| now >= e) {
            return;
        }
        if self.cookies.len() >= MAX_COOKIES {
            self.cookies.remove(0); // Oldest first: cookies are pushed in arrival order.
        }
        self.cookies.push(Cookie {
            name: parsed.name,
            value: parsed.value,
            domain,
            host_only,
            path,
            secure: parsed.secure,
            expires,
        });
    }

    /// The `Cookie:` header value for a request to `url`, or `None` when
    /// nothing in the jar applies: expired cookies are pruned first, then
    /// every cookie whose domain, path and `Secure` flag all match is joined
    /// as RFC 6265 ยง5.4 orders them (longest path first, then oldest first).
    pub fn header_for(&mut self, url: &Url, now: SystemTime) -> Option<String> {
        self.cookies.retain(|c| !c.expires.is_some_and(|e| now >= e));
        let host = url.host_str()?;
        let secure = url.scheme() == "https";
        let path = url.path();
        let mut matching: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|c| (!c.secure || secure) && path_matches(&c.path, path))
            .filter(|c| if c.host_only { c.domain.eq_ignore_ascii_case(host) } else { domain_matches(&c.domain, host) })
            .collect();
        if matching.is_empty() {
            return None;
        }
        matching.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
        Some(matching.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; "))
    }

    /// Cookies currently held (for the tests and the fuzz harness: never
    /// exposes a value).
    #[cfg(any(test, feature = "fuzzing"))]
    pub(crate) fn len(&self) -> usize {
        self.cookies.len()
    }
}

#[cfg(test)]
#[path = "jar_tests.rs"]
mod tests;
