//! The HTTP of a pulled source's signalling, shared by the dialects that speak
//! it (WHEP, Creality, Milestone): the bounded client of [`oxrtc_rest`] built
//! from a source's options (verified TLS unless `#insecure` or pinned by
//! `#fingerprint=`, three redirects that stay on the host written unless
//! `#redirect=any`), and the headers every request of the session carries
//! (`#token` as a bearer, the address's user and password as Basic, then
//! `#header=`), each held as sensitive.

use std::time::Duration;

use base64::Engine;
use oxrtc_core::PeerError;
use oxrtc_rest::{
    Client, ClientConfig, HeaderName, HeaderValue, RedirectPolicy, RedirectScope, RequestBuilder, TlsMode, header,
};
use url::Url;

use super::spec::PullOptions;

/// How long one HTTP request may take, headers to body; connecting is
/// bounded by the same figure on its own.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// Redirects followed.
pub const MAX_REDIRECTS: u8 = 3;

/// The headers every request of a session carries.
pub(crate) type Headers = Vec<(HeaderName, HeaderValue)>;

/// One session's HTTP: the client and the headers every request carries.
pub(crate) struct Http {
    pub(crate) client: Client,
    pub(crate) headers: Headers,
}

impl Http {
    /// The client of a source, and its address without the user and password
    /// it may have been written with.
    pub(crate) fn new(
        options: &PullOptions,
        raw: &str,
        body_cap: usize,
        request_timeout: Duration,
    ) -> Result<(Self, String), PeerError> {
        let mut url = Url::parse(raw).map_err(|_| PeerError::Unsupported("the address is not a URL".to_owned()))?;
        let headers = headers_of(options, &url)?;
        let _ = url.set_username("");
        let _ = url.set_password(None);
        let tls = match (options.insecure, options.tls_pin) {
            (_, Some(pin)) => TlsMode::Pinned(*pin.as_bytes()),
            (true, None) => TlsMode::Insecure,
            (false, None) => TlsMode::Verified,
        };
        let scope = if options.spec().fragment("redirect") == Some("any") {
            RedirectScope::AnyHost
        } else {
            RedirectScope::SameHost
        };
        let client = Client::new(ClientConfig {
            tls,
            connect_timeout: request_timeout,
            request_timeout,
            body_cap,
            max_in_flight: 4,
            redirects: RedirectPolicy { max: MAX_REDIRECTS, scope },
            ..ClientConfig::default()
        });
        Ok((Self { client, headers }, url.into()))
    }

    pub(crate) fn with_headers<'a>(&self, mut request: RequestBuilder<'a>) -> RequestBuilder<'a> {
        for (name, value) in &self.headers {
            request = request.header(name.clone(), value.clone());
        }
        request
    }
}

/// `Authorization` and the operator's own headers, each held as sensitive.
pub(crate) fn headers_of(options: &PullOptions, url: &Url) -> Result<Headers, PeerError> {
    let invalid = |what: &str| PeerError::Unsupported(format!("{what} cannot be sent as an HTTP header"));
    let mut headers: Headers = Vec::new();
    let mut sensitive = |name: HeaderName, value: &str| -> Result<(), PeerError> {
        let mut value = HeaderValue::from_str(value).map_err(|_| invalid("a credential"))?;
        value.set_sensitive(true);
        headers.push((name, value));
        Ok(())
    };
    if let Some(authorization) = authorization_of(options, url) {
        sensitive(header::AUTHORIZATION, &authorization)?;
    }
    for h in &options.headers {
        let name = HeaderName::from_bytes(h.name.as_bytes()).map_err(|_| invalid("a #header name"))?;
        sensitive(name, &h.value)?;
    }
    Ok(headers)
}

/// The `Authorization` a signalling request is sent with, over HTTP or a
/// WebSocket: the `#token` as a bearer, else the address's user and password as
/// `Basic` unless the operator wrote a header of that name.
pub(crate) fn authorization_of(options: &PullOptions, url: &Url) -> Option<String> {
    if let Some(token) = &options.token {
        return Some(format!("Bearer {}", token.expose()));
    }
    let own = options.headers.iter().any(|h| h.name.eq_ignore_ascii_case("authorization"));
    if url.username().is_empty() || own {
        return None;
    }
    let pair = format!("{}:{}", decoded(url.username()), decoded(url.password().unwrap_or_default()));
    Some(format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(pair)))
}

/// A URL's percent-encoded user or password, as the text it stands for.
pub(crate) fn decoded(text: &str) -> String {
    String::from_utf8_lossy(&percent_encoding::percent_decode_str(text).collect::<Vec<u8>>()).into_owned()
}
