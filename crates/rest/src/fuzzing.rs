//! The harness of the `Set-Cookie` parser and jar, for the fuzz target
//! (`fuzz/`) and the property tests: parsing never panics, the jar never
//! grows past its bound, and a cookie set while answering `setter_host`
//! never reaches a `reader_host` RFC 6265 would not send it to.

use std::time::SystemTime;

use url::Url;

use crate::jar::{CookieJar, MAX_COOKIES, parse};

/// `line` stored as if `setter_host` had answered a request to
/// `setter_path`, then the `Cookie:` header the jar would send for a request
/// to `reader_host`/`reader_path` right after. `Err` on the jar growing past
/// [`MAX_COOKIES`], or on that header naming the cookie's value while
/// `reader_host` is neither `setter_host` nor (when the line sets `Domain`) a
/// host that `Domain` covers.
pub fn set_cookie(
    setter_host: &str,
    setter_path: &str,
    line: &str,
    reader_host: &str,
    reader_path: &str,
) -> Result<(), String> {
    let (Ok(set_url), Ok(read_url)) = (
        Url::parse(&format!("https://{setter_host}{setter_path}")),
        Url::parse(&format!("https://{reader_host}{reader_path}")),
    ) else {
        return Ok(()); // Not a usable pair of hosts/paths: nothing to check.
    };
    let mut jar = CookieJar::new();
    let now = SystemTime::now();
    jar.store(&set_url, line, now);
    if jar.len() > MAX_COOKIES {
        return Err(format!("{} cookies held, bound {MAX_COOKIES}", jar.len()));
    }
    let Some(sent) = jar.header_for(&read_url, now) else { return Ok(()) };
    if setter_host.eq_ignore_ascii_case(reader_host) {
        return Ok(()); // The exact host that set it: always allowed.
    }
    let Some(parsed) = parse(line) else { return Err("a header was sent from a line that does not parse".into()) };
    let domain = parsed.domain.map(|d| d.to_ascii_lowercase()).unwrap_or_else(|| setter_host.to_ascii_lowercase());
    let reader = reader_host.to_ascii_lowercase();
    let covered = reader == domain || reader.strip_suffix(domain.as_str()).is_some_and(|rest| rest.ends_with('.'));
    if !covered {
        return Err(format!("a cookie set for {setter_host} ({domain:?}) reached {reader_host}: {sent:?}"));
    }
    Ok(())
}

/// [`set_cookie`] from bytes: the first two bytes pick short host names (so a
/// run has a real chance of the two colliding, which is the interesting
/// case), the rest is the `Set-Cookie` line.
pub fn set_cookie_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&[setter, reader], line)) = data.split_first_chunk::<2>() else { return Ok(()) };
    let hosts = ["a.example", "b.example", "sub.a.example", "a.example.evil.net", "api.a.example"];
    let pick = |byte: u8| hosts.get(usize::from(byte) % hosts.len()).copied().unwrap_or("a.example");
    let (setter_host, reader_host) = (pick(setter), pick(reader));
    let line = std::str::from_utf8(line).unwrap_or_default();
    set_cookie(setter_host, "/v1/login", line, reader_host, "/v1/devices")
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
