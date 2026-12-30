//! OpenID Connect discovery for the JWKS (F20X3): `issuer_discovery: true`.
//!
//! The document at `<issuer>/.well-known/openid-configuration` names the
//! `jwks_uri`. Two rules keep a document that lies from moving the keys
//! elsewhere: its `issuer` must be the configured one (OpenID Connect
//! Discovery 4.3), and the `jwks_uri` must be on the issuer's own origin
//! (scheme, host and port), so an identity server cannot hand the verifier
//! the address of a server it does not run. MediaMTX 1.21.3 has no discovery;
//! its operator copies the `jwks_uri` into `authJWTJWKS` by hand.

use super::json::{self, JsonError};

/// The longest discovery document read, in bytes.
pub const MAX_CONFIGURATION_BYTES: usize = 64 * 1024;

/// Why a discovery document or an URL is refused. Never quotes either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DiscoveryError {
    /// The URL is not `http` or `https` with a host, or holds userinfo.
    #[error("the URL is not an http or https URL with a host and no userinfo")]
    BadUrl,
    /// Not a JSON object.
    #[error("the discovery document is not a JSON object")]
    NotJson,
    /// `issuer` is missing or is not the configured issuer.
    #[error("the discovery document's issuer is not the configured one")]
    IssuerMismatch,
    /// `jwks_uri` is missing, not a string, or not an URL.
    #[error("the discovery document names no usable jwks_uri")]
    NoJwksUri,
    /// `jwks_uri` is on another origin than the issuer.
    #[error("the discovery document's jwks_uri is not on the issuer's origin")]
    OtherOrigin,
}

/// Scheme, lower-case host and port of an URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    https: bool,
    host: String,
    port: u16,
}

impl Origin {
    /// The origin of `url`: `http` or `https`, a host, no userinfo.
    pub fn of(url: &str) -> Result<Self, DiscoveryError> {
        let (https, rest) = if let Some(rest) = strip_scheme(url, "https://") {
            (true, rest)
        } else if let Some(rest) = strip_scheme(url, "http://") {
            (false, rest)
        } else {
            return Err(DiscoveryError::BadUrl);
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = rest.get(..end).ok_or(DiscoveryError::BadUrl)?;
        if authority.is_empty()
            || authority.contains('@')
            || authority.bytes().any(|b| b.is_ascii_control() || b == b' ')
        {
            return Err(DiscoveryError::BadUrl);
        }
        let default = if https { 443 } else { 80 };
        let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
            let close = inner.find(']').ok_or(DiscoveryError::BadUrl)?;
            let host = inner.get(..close).ok_or(DiscoveryError::BadUrl)?;
            let after = inner.get(close + 1..).ok_or(DiscoveryError::BadUrl)?;
            let port = match after.strip_prefix(':') {
                Some(digits) => port_of(digits)?,
                None if after.is_empty() => default,
                None => return Err(DiscoveryError::BadUrl),
            };
            (host, port)
        } else {
            match authority.rsplit_once(':') {
                Some((host, _)) if host.contains(':') => return Err(DiscoveryError::BadUrl),
                Some((host, digits)) => (host, port_of(digits)?),
                None => (authority, default),
            }
        };
        if host.is_empty() || port == 0 {
            return Err(DiscoveryError::BadUrl);
        }
        Ok(Self { https, host: host.to_ascii_lowercase(), port })
    }
}

/// A port is decimal digits and nothing else (`u16::from_str` also takes a
/// leading `+`, which another parser may read differently).
fn port_of(digits: &str) -> Result<u16, DiscoveryError> {
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(DiscoveryError::BadUrl);
    }
    digits.parse().map_err(|_| DiscoveryError::BadUrl)
}

fn strip_scheme<'a>(url: &'a str, scheme: &str) -> Option<&'a str> {
    let head = url.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme).then(|| url.get(scheme.len()..)).flatten()
}

/// The well-known URL of `issuer`: `<issuer>/.well-known/openid-configuration`,
/// the trailing slash of the issuer dropped (OpenID Connect Discovery 4).
pub fn well_known(issuer: &str) -> Result<String, DiscoveryError> {
    Origin::of(issuer)?;
    Ok(format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/')))
}

/// The `jwks_uri` of a discovery document, after the two rules of the module.
pub fn jwks_uri(document: &[u8], issuer: &str) -> Result<String, DiscoveryError> {
    let map = json::parse_object(document).map_err(|error| match error {
        JsonError::DuplicateKey | JsonError::Invalid => DiscoveryError::NotJson,
    })?;
    let own = map.get("issuer").and_then(|value| value.as_str()).ok_or(DiscoveryError::IssuerMismatch)?;
    if own.trim_end_matches('/') != issuer.trim_end_matches('/') {
        return Err(DiscoveryError::IssuerMismatch);
    }
    let uri = map.get("jwks_uri").and_then(|value| value.as_str()).ok_or(DiscoveryError::NoJwksUri)?;
    // the address is written into a request line: one line of visible ASCII, no
    // fragment, no backslash (a parser that reads it as a slash moves the host)
    if uri.bytes().any(|byte| !byte.is_ascii_graphic() || byte == b'\\' || byte == b'#') {
        return Err(DiscoveryError::NoJwksUri);
    }
    let theirs = Origin::of(uri).map_err(|_| DiscoveryError::NoJwksUri)?;
    if theirs != Origin::of(issuer)? {
        return Err(DiscoveryError::OtherOrigin);
    }
    Ok(uri.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_compare_by_scheme_host_and_port() {
        let a = Origin::of("https://Idp.Example/realms/x").expect("a");
        assert_eq!(a, Origin::of("https://idp.example:443/other?q=1").expect("b"));
        assert_ne!(a, Origin::of("http://idp.example/").expect("c"));
        assert_ne!(a, Origin::of("https://idp.example:8443/").expect("d"));
        assert_ne!(a, Origin::of("https://idp.example.evil/").expect("e"));
        assert_eq!(Origin::of("http://[::1]:8080/x").expect("v6"), Origin::of("http://[::1]:8080").expect("v6"));
    }

    #[test]
    fn urls_that_are_not_origins_are_refused() {
        for url in [
            "ftp://idp.example/",
            "idp.example/",
            "https://",
            "https://user:pw@idp.example/",
            "https://idp.example@evil.example/",
            "https://idp.example:0/",
            "https://idp.example:99999/",
            "https://[::1/",
            "https://idp .example/",
            "",
        ] {
            assert_eq!(Origin::of(url), Err(DiscoveryError::BadUrl), "{url}");
        }
    }

    #[test]
    fn a_port_is_digits_only_and_a_jwks_uri_is_one_clean_line() {
        assert_eq!(Origin::of("https://idp.example:+443/"), Err(DiscoveryError::BadUrl));
        assert_eq!(Origin::of("https://idp.example:-1/"), Err(DiscoveryError::BadUrl));
        let issuer = "https://idp.example";
        for uri in [
            "https://idp.example/certs\r\nX-Evil: 1",
            "https://idp.example/certs HTTP/1.1\r\n",
            "https://idp.example/a b",
            "https://idp.example/a\tb",
            "https://idp.example/a\\b",
            "https://idp.example/a#frag",
            "https://idp.example\\.evil.example/",
            "https://idp.example/\u{7f}",
        ] {
            let document = format!(r#"{{"issuer":"{issuer}","jwks_uri":{}}}"#, serde_json::Value::from(uri));
            assert_eq!(jwks_uri(document.as_bytes(), issuer), Err(DiscoveryError::NoJwksUri), "{uri:?}");
        }
    }

    #[test]
    fn the_well_known_url_drops_the_issuers_trailing_slash() {
        assert_eq!(
            well_known("https://idp.example/realms/main").as_deref(),
            Ok("https://idp.example/realms/main/.well-known/openid-configuration")
        );
        assert_eq!(
            well_known("https://idp.example/").as_deref(),
            Ok("https://idp.example/.well-known/openid-configuration")
        );
        assert_eq!(well_known("idp.example"), Err(DiscoveryError::BadUrl));
    }

    #[test]
    fn the_jwks_uri_must_be_on_the_issuers_origin_and_the_issuer_must_match() {
        let issuer = "https://idp.example/realms/main";
        let good =
            br#"{"issuer":"https://idp.example/realms/main","jwks_uri":"https://idp.example/realms/main/certs"}"#;
        assert_eq!(jwks_uri(good, issuer).as_deref(), Ok("https://idp.example/realms/main/certs"));
        let slash = br#"{"issuer":"https://idp.example/realms/main/","jwks_uri":"https://idp.example/c"}"#;
        assert_eq!(jwks_uri(slash, issuer).as_deref(), Ok("https://idp.example/c"));
        let elsewhere = br#"{"issuer":"https://idp.example/realms/main","jwks_uri":"https://evil.example/certs"}"#;
        assert_eq!(jwks_uri(elsewhere, issuer), Err(DiscoveryError::OtherOrigin));
        let downgraded = br#"{"issuer":"https://idp.example/realms/main","jwks_uri":"http://idp.example/certs"}"#;
        assert_eq!(jwks_uri(downgraded, issuer), Err(DiscoveryError::OtherOrigin));
        let liar = br#"{"issuer":"https://other.example","jwks_uri":"https://idp.example/certs"}"#;
        assert_eq!(jwks_uri(liar, issuer), Err(DiscoveryError::IssuerMismatch));
        let none = br#"{"issuer":"https://idp.example/realms/main"}"#;
        assert_eq!(jwks_uri(none, issuer), Err(DiscoveryError::NoJwksUri));
        let typed = br#"{"issuer":"https://idp.example/realms/main","jwks_uri":7}"#;
        assert_eq!(jwks_uri(typed, issuer), Err(DiscoveryError::NoJwksUri));
        assert_eq!(jwks_uri(b"[]", issuer), Err(DiscoveryError::NotJson));
        let twice = br#"{"issuer":"https://idp.example/realms/main","jwks_uri":"https://idp.example/a","jwks_uri":"https://evil.example/b"}"#;
        assert_eq!(jwks_uri(twice, issuer), Err(DiscoveryError::NotJson));
    }
}
