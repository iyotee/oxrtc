//! The bounded HTTPS client every vendor cloud crate sends its REST calls
//! through: `GET`/`POST`/`PUT` with a JSON, form or raw body, headers of the
//! caller's own, a cookie jar ([`crate::jar`]), same-origin redirects with
//! credentials kept and cross-origin ones followed bare ([`crate::redirect`]),
//! a response body cap, a per-request deadline and a per-client limit on
//! requests in flight.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, SET_COOKIE, USER_AGENT};
use http::{HeaderName, HeaderValue, Method, Request, StatusCode};
use http_body_util::Full;
use oxrtc_net::Tls;
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::Semaphore;
use url::Url;

use crate::connection::{self, Origin, TlsMode};
use crate::error::RestError;
use crate::jar::CookieJar;
use crate::redirect::{self, RedirectPolicy, RedirectScope};

/// Response body larger than this is [`RestError::TooLarge`].
pub const DEFAULT_BODY_CAP: usize = 1024 * 1024;

/// What goes with a request.
#[derive(Debug, Clone)]
enum Body {
    None,
    Bytes { content_type: HeaderValue, bytes: Bytes },
}

/// How [`Client`] is built.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// Trusted besides the operating system's own roots (a vendor's private
    /// test fixture, in tests).
    pub extra_roots: Vec<Vec<u8>>,
    /// Sent as `User-Agent` unless a request sets its own (a vendor that
    /// refuses the default, decided and recorded per vendor).
    pub user_agent: HeaderValue,
    /// How long connecting and the TLS handshake may take.
    pub connect_timeout: Duration,
    /// How long one request may take once connected, headers to body.
    pub request_timeout: Duration,
    /// Largest response body accepted.
    pub body_cap: usize,
    /// Requests of this client in flight at once; past it, the next request
    /// is refused at once with [`RestError::Busy`] rather than queued
    /// without bound.
    pub max_in_flight: usize,
    /// How the certificate of an `https` origin is trusted.
    pub tls: TlsMode,
    /// How many redirects are followed, and where.
    pub redirects: RedirectPolicy,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            extra_roots: Vec::new(),
            user_agent: HeaderValue::from_static(concat!("oxrtc/", env!("CARGO_PKG_VERSION"))),
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(15),
            body_cap: DEFAULT_BODY_CAP,
            max_in_flight: 8,
            tls: TlsMode::Verified,
            redirects: RedirectPolicy::default(),
        }
    }
}

/// A vendor cloud's bounded HTTPS client: one jar of cookies, shared by every
/// request it sends (so a login's session cookie reaches the next call).
#[derive(Debug)]
pub struct Client {
    tls: Tls,
    jar: Mutex<CookieJar>,
    config: ClientConfig,
    in_flight: Arc<Semaphore>,
}

/// The decoded answer to a request: the status, the headers (lower-cased
/// names) and the body, within the client's cap.
#[derive(Debug, Clone)]
pub struct RestResponse {
    /// The HTTP status code.
    pub status: u16,
    /// Every response header, in the order the server sent them, names
    /// unchanged (callers compare with [`RestResponse::header`], which is
    /// case-insensitive).
    pub headers: Vec<(String, String)>,
    /// The body, within the client's body cap.
    pub body: Bytes,
    /// The address that answered: the request's own, or where its redirects
    /// ended. May hold a query that is a credential: never log it whole.
    pub url: String,
}

impl RestResponse {
    /// The first value of `name` (case-insensitive), if the response has one.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// The body read as JSON. [`RestError::Decode`] when it is not `T`'s
    /// shape; never repeats the body (it may hold a token the caller asked
    /// for, never one that is not its own).
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, RestError> {
        serde_json::from_slice(&self.body).map_err(|e| RestError::Decode(e.to_string()))
    }
}

impl Client {
    /// A client with an empty cookie jar.
    pub fn new(config: ClientConfig) -> Self {
        Self {
            tls: Tls::new(config.extra_roots.clone()),
            jar: Mutex::new(CookieJar::new()),
            in_flight: Arc::new(Semaphore::new(config.max_in_flight)),
            config,
        }
    }

    /// Begins a `GET` request to `url`. `Err` when `url` does not parse or
    /// is not `http`/`https`: nothing is sent.
    pub fn get(&self, url: &str) -> Result<RequestBuilder<'_>, RestError> {
        self.request(Method::GET, url)
    }

    /// Begins a `POST` request to `url`.
    pub fn post(&self, url: &str) -> Result<RequestBuilder<'_>, RestError> {
        self.request(Method::POST, url)
    }

    /// Begins a `PUT` request to `url`.
    pub fn put(&self, url: &str) -> Result<RequestBuilder<'_>, RestError> {
        self.request(Method::PUT, url)
    }

    /// Begins a `PATCH` request to `url`.
    pub fn patch(&self, url: &str) -> Result<RequestBuilder<'_>, RestError> {
        self.request(Method::PATCH, url)
    }

    /// Begins a `DELETE` request to `url`.
    pub fn delete(&self, url: &str) -> Result<RequestBuilder<'_>, RestError> {
        self.request(Method::DELETE, url)
    }

    /// Begins an `OPTIONS` request to `url`.
    pub fn options(&self, url: &str) -> Result<RequestBuilder<'_>, RestError> {
        self.request(Method::OPTIONS, url)
    }

    /// Begins a request of any `method` to `url`.
    pub fn request(&self, method: Method, url: &str) -> Result<RequestBuilder<'_>, RestError> {
        let url = Url::parse(url).map_err(|e| RestError::Invalid(e.to_string()))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(RestError::Invalid("not an HTTP(S) URL".into()));
        }
        Ok(RequestBuilder { client: self, method, url, headers: Vec::new(), body: Body::None })
    }

    /// Sends one request, following redirects: the same credentials
    /// (`Authorization`, cookies) on a same-origin redirect, none on a
    /// cross-origin one; a loop (back to an address already visited) or more
    /// than [`MAX_REDIRECTS`] redirects is refused.
    async fn send(
        &self,
        mut method: Method,
        mut url: Url,
        mut headers: Vec<(HeaderName, HeaderValue)>,
        mut body: Body,
    ) -> Result<RestResponse, RestError> {
        let _permit = self.in_flight.try_acquire().map_err(|_| RestError::Busy)?;
        let mut visited = vec![url.clone()];
        // Cookies go out only while the chain has stayed on the origin the
        // caller named: the jar keys a cookie by host, not by port or scheme, so
        // a hop to another port of the same host would otherwise carry them.
        let mut cookies_allowed = true;
        let policy = self.config.redirects;
        for redirects in 0..=policy.max {
            let origin = Origin::of(&url)?;
            let own_user_agent = headers.iter().any(|(n, _)| *n == USER_AGENT);
            let path_and_query = url[url::Position::BeforePath..url::Position::AfterQuery].to_owned();
            let mut host = url.host_str().unwrap_or_default().to_owned();
            if let Some(port) = url.port() {
                host.push_str(&format!(":{port}"));
            }
            let mut request =
                Request::builder().method(method.clone()).uri(&path_and_query).header(http::header::HOST, host);
            if !own_user_agent {
                request = request.header(USER_AGENT, self.config.user_agent.clone());
            }
            for (name, value) in &headers {
                request = request.header(name.clone(), value.clone());
            }
            let now = SystemTime::now();
            let cookie =
                cookies_allowed.then(|| self.jar.lock().unwrap_or_else(|e| e.into_inner()).header_for(&url, now));
            if let Some(Some(cookie)) = cookie {
                request = request
                    .header(COOKIE, HeaderValue::from_str(&cookie).map_err(|e| RestError::Invalid(e.to_string()))?);
            }
            let request = match &body {
                Body::None => request.body(Full::new(Bytes::new())),
                Body::Bytes { content_type, bytes } => {
                    request.header(CONTENT_TYPE, content_type.clone()).body(Full::new(bytes.clone()))
                }
            }
            .map_err(|e| RestError::Invalid(e.to_string()))?;
            let response = connection::once(
                &origin,
                &self.tls,
                self.config.tls,
                self.config.connect_timeout,
                self.config.request_timeout,
                request,
                self.config.body_cap,
            )
            .await?;
            for value in response.headers().get_all(SET_COOKIE) {
                if let Ok(text) = value.to_str() {
                    self.jar.lock().unwrap_or_else(|e| e.into_inner()).store(&url, text, now);
                }
            }
            let status = response.status();
            if status.is_redirection()
                && let Some(location) = response.headers().get(http::header::LOCATION)
            {
                if redirects == policy.max {
                    return Err(RestError::TooManyRedirects);
                }
                let location = location.to_str().map_err(|_| RestError::BadRedirect)?;
                let next = redirect::resolve(&url, location)?;
                if visited.contains(&next) {
                    return Err(RestError::TooManyRedirects);
                }
                match policy.scope {
                    RedirectScope::Origin => {
                        if !redirect::same_origin(&url, &next) {
                            headers.clear();
                            body = Body::None;
                            cookies_allowed = false;
                        }
                    }
                    RedirectScope::SameHost | RedirectScope::AnyHost => {
                        if redirect::downgrades(&url, &next) {
                            return Err(RestError::RedirectRefused("a cleartext address from a secure one"));
                        }
                        if !redirect::same_host(&url, &next) {
                            if policy.scope == RedirectScope::SameHost {
                                return Err(RestError::RedirectRefused("another host"));
                            }
                            headers.clear();
                            cookies_allowed = false;
                        }
                    }
                }
                // What HTTP itself defines (RFC 9110 section 15.4.4): 303, and 301/302 on a POST, become a GET.
                if status == StatusCode::SEE_OTHER || (matches!(status.as_u16(), 301 | 302) && method == Method::POST) {
                    method = Method::GET;
                    body = Body::None;
                }
                visited.push(next.clone());
                url = next;
                continue;
            }
            let (parts, body) = response.into_parts();
            let headers = parts
                .headers
                .iter()
                .filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_owned(), v.to_owned())))
                .collect();
            return Ok(RestResponse { status: parts.status.as_u16(), headers, body, url: url.into() });
        }
        Err(RestError::TooManyRedirects)
    }
}

/// One request, built up before [`RequestBuilder::send`].
pub struct RequestBuilder<'a> {
    client: &'a Client,
    method: Method,
    url: Url,
    headers: Vec<(HeaderName, HeaderValue)>,
    body: Body,
}

impl<'a> RequestBuilder<'a> {
    /// Adds a header, sent to this request's origin and (same-origin
    /// redirects only) to where it is redirected.
    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.headers.push((name, value));
        self
    }

    /// `Authorization: Bearer <token>`, with the token held as
    /// [`HeaderValue::set_sensitive`] so it is never in a `Debug` of the
    /// request.
    pub fn bearer(mut self, token: &str) -> Result<Self, RestError> {
        let mut value =
            HeaderValue::from_str(&format!("Bearer {token}")).map_err(|e| RestError::Invalid(e.to_string()))?;
        value.set_sensitive(true);
        self.headers.push((AUTHORIZATION, value));
        Ok(self)
    }

    /// `value` serialized as the body, `Content-Type: application/json`.
    pub fn json_body(mut self, value: &impl Serialize) -> Result<Self, RestError> {
        let bytes = serde_json::to_vec(value).map_err(|e| RestError::Invalid(e.to_string()))?;
        self.body =
            Body::Bytes { content_type: HeaderValue::from_static("application/json"), bytes: Bytes::from(bytes) };
        Ok(self)
    }

    /// `pairs` form-encoded as the body, `Content-Type:
    /// application/x-www-form-urlencoded`.
    pub fn form_body(mut self, pairs: &[(&str, &str)]) -> Self {
        let encoded = form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish();
        self.body = Body::Bytes {
            content_type: HeaderValue::from_static("application/x-www-form-urlencoded"),
            bytes: Bytes::from(encoded),
        };
        self
    }

    /// `bytes` as the body, with the given `Content-Type`.
    pub fn raw_body(mut self, content_type: &str, bytes: Vec<u8>) -> Result<Self, RestError> {
        let content_type = HeaderValue::from_str(content_type).map_err(|e| RestError::Invalid(e.to_string()))?;
        self.body = Body::Bytes { content_type, bytes: Bytes::from(bytes) };
        Ok(self)
    }

    /// Sends the request, following redirects: the same credentials on a
    /// same-origin redirect, none on a cross-origin one, up to
    /// [`MAX_REDIRECTS`].
    pub async fn send(self) -> Result<RestResponse, RestError> {
        self.client.send(self.method, self.url, self.headers, self.body).await
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
