//! Where a redirect leads, and whether it stays on the same origin: the
//! scheme, host and port together, as RFC 6454 defines an origin (two
//! `https` URLs of the same host on different ports are two origins, and so
//! are `http` and `https` of the same host).

use url::Url;

use crate::error::RestError;

/// Most redirects a request follows before [`RestError::TooManyRedirects`]:
/// five followed, the sixth refused.
pub const MAX_REDIRECTS: u8 = 5;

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
    fn resolve_follows_a_relative_location_and_refuses_another_scheme() {
        let from = Url::parse("https://api.example/v1/login").unwrap();
        assert_eq!(resolve(&from, "/v1/session").unwrap().as_str(), "https://api.example/v1/session");
        assert_eq!(resolve(&from, "https://other.example/x").unwrap().as_str(), "https://other.example/x");
        assert_eq!(resolve(&from, "ftp://other.example/x"), Err(RestError::BadRedirect));
        assert_eq!(resolve(&from, "https://exa mple/x"), Err(RestError::BadRedirect));
    }
}
