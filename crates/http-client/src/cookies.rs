//! A source's cookie jar: what an origin sets, returned to that origin only.
//!
//! CDNs that sign their segment URLs with a cookie need one, and MediaMTX has
//! one (Go's `cookiejar`). The rules here are the strict reading of RFC 6265:
//!
//! - a cookie belongs to the host and port that set it. A `Domain` attribute
//!   is ignored, so a cookie is never widened to a sibling host (go2rtc has
//!   no jar at all);
//! - `Secure` is honoured both ways: never sent over plain HTTP, and not
//!   accepted from it;
//! - `Path` is a prefix match on a segment boundary, the default path is the
//!   directory of the request;
//! - `Max-Age` (or `Expires`) in the past deletes;
//! - at most [`MAX_COOKIES`] cookies, each name and value at most
//!   [`MAX_COOKIE_BYTES`]: a hostile origin cannot grow the jar nor push out
//!   a cookie that is already kept.

use std::time::{SystemTime, UNIX_EPOCH};

/// Cookies kept for one source.
pub const MAX_COOKIES: usize = 16;
/// Largest name plus value of a cookie.
pub const MAX_COOKIE_BYTES: usize = 4096;

/// Where a cookie comes from or goes to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Site<'a> {
    pub(crate) host: &'a str,
    pub(crate) port: u16,
    pub(crate) tls: bool,
    /// The path of the request, without its query.
    pub(crate) path: &'a str,
}

#[derive(Clone)]
struct Cookie {
    host: String,
    port: u16,
    name: String,
    value: String,
    path: String,
    secure: bool,
    /// Unix seconds; `None` lasts as long as the source.
    expires: Option<u64>,
}

/// The jar of one source.
#[derive(Default)]
pub(crate) struct Jar {
    cookies: Vec<Cookie>,
    /// Cookies refused for the size limits, for the log and the tests.
    pub(crate) refused: u64,
}

impl std::fmt::Debug for Jar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Jar").field("cookies", &self.cookies.len()).field("refused", &self.refused).finish()
    }
}

/// Seconds since the epoch.
pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn token_ok(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?={}".contains(&b))
}

fn value_ok(value: &str) -> bool {
    value.bytes().all(|b| b == b' ' || (b.is_ascii_graphic() && b != b';' && b != b','))
}

/// The directory of a request path: its default cookie path.
fn default_path(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(end) => path.get(..end).unwrap_or("/").to_owned(),
    }
}

fn path_matches(request: &str, cookie: &str) -> bool {
    request == cookie
        || (request.starts_with(cookie)
            && (cookie.ends_with('/') || request.as_bytes().get(cookie.len()) == Some(&b'/')))
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// An HTTP date (`Sun, 06 Nov 1994 08:49:37 GMT`) as Unix seconds.
fn http_date(text: &str) -> Option<u64> {
    let mut parts = text.split_whitespace();
    let first = parts.next()?;
    let day = if first.ends_with(',') { parts.next()? } else { first };
    let (day, month, year, clock) =
        (day.parse::<i64>().ok()?, parts.next()?, parts.next()?.parse::<i64>().ok()?, parts.next()?);
    let month = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"]
        .iter()
        .position(|m| month.get(..3).is_some_and(|got| got.eq_ignore_ascii_case(m)))?;
    let mut clock = clock.split(':').map(|n| n.parse::<i64>().ok());
    let (h, m, s) = (clock.next()??, clock.next()??, clock.next()??);
    if !(1..=31).contains(&day) || !(0..24).contains(&h) || !(0..60).contains(&m) || !(0..61).contains(&s) {
        return None;
    }
    let days = days_from_civil(year, i64::try_from(month).ok()? + 1, day);
    u64::try_from(days * 86_400 + h * 3600 + m * 60 + s).ok()
}

impl Jar {
    /// Takes one `Set-Cookie` header the origin at `site` sent, at `now`.
    /// Anything malformed, `Secure` from a plain connection, or beyond the
    /// limits is ignored.
    pub(crate) fn store(&mut self, site: &Site<'_>, header: &str, now: u64) {
        let mut parts = header.split(';');
        let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else { return };
        let (name, value) = (name.trim(), value.trim().trim_matches('"'));
        if !token_ok(name) || !value_ok(value) {
            return;
        }
        if name.len() + value.len() > MAX_COOKIE_BYTES {
            self.refused += 1;
            return;
        }
        let (mut path, mut secure, mut expires, mut max_age) = (default_path(site.path), false, None, None);
        for attribute in parts {
            let (key, val) = attribute.split_once('=').map_or((attribute.trim(), ""), |(k, v)| (k.trim(), v.trim()));
            if key.eq_ignore_ascii_case("path") && val.starts_with('/') {
                path = val.to_owned();
            } else if key.eq_ignore_ascii_case("secure") {
                secure = true;
            } else if key.eq_ignore_ascii_case("max-age") {
                max_age = val.parse::<i64>().ok();
            } else if key.eq_ignore_ascii_case("expires") {
                expires = http_date(val);
            }
            // Domain, HttpOnly, SameSite: a cookie is host-only here.
        }
        if secure && !site.tls {
            return;
        }
        // Max-Age wins over Expires (RFC 6265 5.3 step 3).
        let expires = match max_age {
            Some(secs) if secs <= 0 => Some(0),
            Some(secs) => Some(now.saturating_add(secs.unsigned_abs())),
            None => expires,
        };
        let host = site.host.to_ascii_lowercase();
        let same = |c: &Cookie| c.host == host && c.port == site.port && c.name == name && c.path == path;
        self.cookies.retain(|c| !same(c) && c.expires.is_none_or(|at| at > now));
        if expires.is_some_and(|at| at <= now) {
            return;
        }
        if self.cookies.len() >= MAX_COOKIES {
            self.refused += 1;
            return;
        }
        self.cookies.push(Cookie {
            host,
            port: site.port,
            name: name.to_owned(),
            value: value.to_owned(),
            path,
            secure,
            expires,
        });
    }

    /// The `Cookie` header value for a request to `site`, if any cookie goes.
    pub(crate) fn header(&self, site: &Site<'_>, now: u64) -> Option<String> {
        let host = site.host.to_ascii_lowercase();
        let mut matching: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|c| {
                c.host == host
                    && c.port == site.port
                    && (!c.secure || site.tls)
                    && c.expires.is_none_or(|at| at > now)
                    && path_matches(site.path, &c.path)
            })
            .collect();
        if matching.is_empty() {
            return None;
        }
        // Longer paths first, as RFC 6265 5.4 asks.
        matching.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
        Some(matching.iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; "))
    }

    /// How many cookies are kept.
    #[cfg(any(test, feature = "fuzzing"))]
    pub(crate) fn len(&self) -> usize {
        self.cookies.len()
    }
}

#[cfg(test)]
#[path = "cookies_tests.rs"]
mod tests;
