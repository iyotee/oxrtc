//! How a request leaves: the engine talks to a [`Transport`], and the one a
//! server uses is [`CallerTransport`] over `oxrtc-http-client`'s `HttpCaller`.
//! A test puts a recorder in its place.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use bytes::Bytes;
use oxrtc_http_client::{Call, CallError, CallReply, CallTls, CallerConfig, HttpCaller};
use thiserror::Error;

use crate::config::{ConfigError, Endpoint};
use crate::url::HookUrl;

/// A request to send. The URL is exposed to the transport only.
#[derive(Debug, Clone)]
pub struct HookRequest {
    /// `POST`, `PUT`, `PATCH` or `GET`.
    pub method: String,
    /// Where to.
    pub url: HookUrl,
    /// Every header: the endpoint's, the delivery's and the signature's.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Bytes,
    /// The whole call is cut at this.
    pub deadline: Duration,
}

/// What came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookReply {
    /// The status code.
    pub status: u16,
    /// `Retry-After`, as written.
    pub retry_after: Option<String>,
    /// The first bytes of the body.
    pub excerpt: Vec<u8>,
}

/// Why there is no answer. The texts never hold the URL.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TransportError {
    /// No connection.
    #[error("could not connect")]
    Connect,
    /// The handshake failed: why, without the host.
    #[error("{0}")]
    Tls(String),
    /// The deadline passed.
    #[error("timed out")]
    Timeout,
    /// The connection ended before the answer.
    #[error("the connection ended before the answer")]
    Reset,
    /// Not HTTP.
    #[error("the answer is not valid HTTP")]
    Protocol,
    /// The request is not one.
    #[error("the request is not valid: {0}")]
    Invalid(String),
}

impl From<CallError> for TransportError {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Invalid(why) => Self::Invalid(why.to_owned()),
            CallError::Connect => Self::Connect,
            CallError::Tls(text) => Self::Tls(text),
            CallError::Timeout => Self::Timeout,
            CallError::Reset => Self::Reset,
            CallError::Protocol => Self::Protocol,
        }
    }
}

/// A boxed future, so the engine holds a transport as a trait object.
pub type Sending<'a> = Pin<Box<dyn Future<Output = Result<HookReply, TransportError>> + Send + 'a>>;

/// Sends the requests of one endpoint at a time or many: it must be callable
/// from several tasks.
pub trait Transport: Send + Sync + 'static {
    /// Sends `request` for the endpoint called `endpoint`.
    fn send<'a>(&'a self, endpoint: &'a str, request: HookRequest) -> Sending<'a>;
}

/// One [`HttpCaller`] per endpoint: the trust, the pin and the connect
/// timeout are the endpoint's own.
pub struct CallerTransport {
    callers: HashMap<String, HttpCaller>,
}

impl std::fmt::Debug for CallerTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallerTransport").field("endpoints", &self.callers.len()).finish()
    }
}

impl CallerTransport {
    /// Builds the callers, reading each `tls.ca_file`.
    ///
    /// # Errors
    /// A `ca_file` that cannot be read or holds no certificate; the error
    /// names the key and never the path's content.
    pub fn build(endpoints: &[Endpoint], user_agent: &str) -> Result<Self, ConfigError> {
        let mut callers = HashMap::new();
        for endpoint in endpoints {
            let at = |key: &str| format!("endpoints.{}.tls.{key}", endpoint.name);
            let extra_roots = match &endpoint.tls.ca_file {
                Some(path) => {
                    let pem =
                        std::fs::read(path).map_err(|_| ConfigError::new(at("ca_file"), "the file cannot be read"))?;
                    oxrtc_net::pem_roots(&pem).map_err(|why| ConfigError::new(at("ca_file"), why))?
                }
                None => Vec::new(),
            };
            let tls = match (endpoint.tls.pin_sha256, endpoint.tls.insecure) {
                (Some(pin), _) => CallTls::Pinned(pin),
                (None, true) => CallTls::Insecure,
                (None, false) => CallTls::Verify,
            };
            let cfg = CallerConfig {
                user_agent: user_agent.to_owned(),
                extra_roots,
                tls,
                connect_timeout: Duration::from_millis(u64::from(endpoint.connect_timeout_ms)),
            };
            callers.insert(endpoint.name.clone(), HttpCaller::new(cfg));
        }
        Ok(Self { callers })
    }
}

impl Transport for CallerTransport {
    fn send<'a>(&'a self, endpoint: &'a str, request: HookRequest) -> Sending<'a> {
        Box::pin(async move {
            let caller =
                self.callers.get(endpoint).ok_or_else(|| TransportError::Invalid("an unknown endpoint".into()))?;
            let url = url::Url::parse(request.url.expose()).map_err(|_| TransportError::Invalid("the URL".into()))?;
            let call = Call {
                method: request.method,
                url,
                headers: request.headers,
                body: request.body,
                deadline: request.deadline,
            };
            let CallReply { status, retry_after, excerpt, .. } = caller.call(&call).await?;
            Ok(HookReply { status, retry_after, excerpt })
        })
    }
}
