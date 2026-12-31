//! Where a redirect leads, and whether it stays on the same origin: the
//! scheme, host and port together, as RFC 6454 defines an origin (two
//! `https` URLs of the same host on different ports are two origins, and so
//! are `http` and `https` of the same host).

use url::Url;

use crate::error::RestError;

/// Most redirects a request follows before [`RestError::TooManyRedirects`]:
/// five followed, the sixth refused.
pub const MAX_REDIRECTS: u8 = 5;

/// Where a redirect may lead, and what goes along.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RedirectScope {
    /// Anywhere: the credentials and the body go only while the chain stays on
    /// the origin the caller named (scheme, host and port), a hop elsewhere is
    /// followed bare. What a vendor's cloud API gets.
    #[default]
    Origin,
    /// Only to the same host (any port, the same scheme or an upgrade from
    /// `http` to `https`): the credentials and the body go along, a hop to
    /// another host is [`RestError::RedirectRefused`]. WHEP's default: a
    /// redirect must not carry a bearer token, or make this server dial an
    /// address the operator did not write.
    SameHost,
    /// Anywhere that is not a downgrade from `https`: the credentials stay with
    /// the host they were written for, the body goes on (`#redirect=any`).
    AnyHost,
}

/// How many redirects a request follows, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedirectPolicy {
    /// Most redirects followed: the next one is [`RestError::TooManyRedirects`].
    pub max: u8,
    /// Where they may lead.
    pub scope: RedirectScope,
}

impl Default for RedirectPolicy {
    fn default() -> Self {
        Self { max: MAX_REDIRECTS, scope: RedirectScope::Origin }
    }
}

/// `a` and `b` name the same host (the port and the scheme may differ): what
/// [`RedirectScope::SameHost`] keeps a chain to, for a caller that addresses
/// what such a chain named.
pub fn same_host(a: &Url, b: &Url) -> bool {
    a.host_str().is_some() && a.host_str() == b.host_str()
}

/// `from` is `https` and `to` is not: a hop that would send in clear what was
/// sent encrypted.
pub(crate) fn downgrades(from: &Url, to: &Url) -> bool {
    from.scheme() == "https" && to.scheme() != "https"
}

/// `a` and `b`'s scheme, host and port (after the scheme's default) are the
/// same.
pub(crate) fn same_origin(a: &Url, b: &Url) -> bool {
    (a.scheme(), a.host_str(), a.port_or_known_default()) == (b.scheme(), b.host_str(), b.port_or_known_default())
}

/// `location` resolved against `from`, refused when it is not an HTTP(S) URL.
pub(crate) fn resolve(from: &Url, location: &str) -> Result<Url, RestError> {
    let next = from.join(location).map_err(|_| RestError::BadRedirect)?;
    if matches!(next.scheme(), "http" | "https") { Ok(next) } else { Err(RestError::BadRedirect) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_origin_needs_scheme_host_and_port_all_equal() {
        let a = Url::parse("https://api.example/x").unwrap();
        assert!(same_origin(&a, &Url::parse("https://api.example/y?q=1").unwrap()));
        assert!(!same_origin(&a, &Url::parse("http://api.example/x").unwrap()), "scheme differs");
        assert!(!same_origin(&a, &Url::parse("https://other.example/x").unwrap()), "host differs");
        assert!(!same_origin(&a, &Url::parse("https://api.example:8443/x").unwrap()), "port differs");
        assert!(same_origin(&a, &Url::parse("https://api.example:443/x").unwrap()), "443 is https's default");
    }

    #[test]
    fn the_same_host_ignores_scheme_and_port_and_a_downgrade_is_only_from_https() {
        let http = Url::parse("http://cam.lan:8889/x").unwrap();
        let https = Url::parse("https://cam.lan:8890/x").unwrap();
        assert!(same_host(&http, &https));
        assert!(!same_host(&http, &Url::parse("http://other.lan/x").unwrap()));
        assert!(!downgrades(&http, &https), "http to https is an upgrade");
        assert!(downgrades(&https, &http));
        assert!(!downgrades(&https, &https));
    }

    #[test]
    fn resolve_follows_a_relative_location_and_refuses_another_scheme() {
        let from = Url::parse("https://api.example/v1/login").unwrap();
        assert_eq!(resolve(&from, "/v1/session").unwrap().as_str(), "https://api.example/v1/session");
        assert_eq!(resolve(&from, "https://other.example/x").unwrap().as_str(), "https://other.example/x");
        assert_eq!(resolve(&from, "ftp://other.example/x"), Err(RestError::BadRedirect));
        assert_eq!(resolve(&from, "https://exa mple/x"), Err(RestError::BadRedirect));
    }
}
