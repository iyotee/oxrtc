//! Camera ingest for oxrtc: `http://` and `https://` sources, the webcams
//! that serve Motion JPEG and the origins that serve HLS.
//!
//! [`HttpFactory`] registers for both schemes. A source is a URL a camera
//! answers a `GET` on, with one of two shapes, told by the response's
//! `Content-Type`:
//!
//! - **A stream**: `multipart/x-mixed-replace`, one JPEG per part, for as long
//!   as the camera keeps the response open ([`multipart`] is the reader).
//! - **A picture**: `image/jpeg` (or no type, or `application/octet-stream`):
//!   one JPEG per request. go2rtc asks again the moment it has the picture;
//!   this driver waits `#interval=<milliseconds>` (100 by default) between the
//!   starts of two requests, on the same connection when the camera keeps it
//!   open.
//!
//! A URL whose path ends in `.m3u8` or `.m3u`, one with `#hls`, and a response
//! that is a playlist by its `Content-Type` or its first line are an HLS
//! source: the `hls` module reads it, live or on demand.
//!
//! The track of a webcam is `video, JPEG` at 90 kHz: pictures are published as they are,
//! each one a keyframe, never decoded. A body that does not start as a JPEG is
//! skipped.
//!
//! Credentials come from the URL's user information, answered to a `401` as
//! Basic or Digest, and go to that origin only (a redirect to another drops
//! them). `https` verifies the certificate against the operating system's
//! trusted roots. `#timeout=N` sets the stall timeout in seconds, as for an
//! RTSP camera. Logs and errors name a source only in its redacted form.
#![forbid(unsafe_code)]

mod bodies;
mod client;
mod cookies;
mod driver;
mod eof;
mod fetch;
/// The harness of the fuzz target (`fuzz/`) and its stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;
mod hls;
pub mod oneshot;
mod policy;
mod pool;
mod ranges;
mod reply;
mod target;
pub mod tts;

use std::sync::Arc;
use std::time::Duration;

use http::HeaderValue;
use oxrtc_core::spec::MAX_TIMEOUT_SECS;
// The parser a raw socket reads too (F14, RAWF4): `crate::multipart` as before.
use oxrtc_core::{FactoryCtx, SourceDriver, SourceFactory, SourceSpec, SpecError};
use oxrtc_rawfmt::multipart;

pub use bodies::{Bodies, Body};
pub use client::{Client, Request, Stats, UrlCheck};
pub use cookies::{MAX_COOKIE_BYTES, MAX_COOKIES};
pub use driver::MAX_PICTURE_BYTES;
pub use fetch::{MAX_HEAD_BYTES, MAX_REDIRECTS};
pub use oneshot::{Call, CallError, CallReply, CallTls, CallerConfig, Fetched, HttpCaller};
pub use policy::{OwnEndpoints, Policy};
pub use pool::{Budget, GLOBAL, PER_ORIGIN, PER_SOURCE};
pub use ranges::{ByteRange, ContentRange, parse_content_range};
pub use reply::{Head, Kind, Reply};
pub use target::{DEFAULT_INTERVAL, INTERVAL_MS};
pub use tts::{HttpTts, HttpTtsSettings};

use crate::driver::HttpDriver;
use oxrtc_net::Tls;

/// How the HTTP client behaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpClientConfig {
    /// Stall timeout of a camera whose source has no `#timeout=N`.
    pub default_stall_timeout: Duration,
    /// `User-Agent` sent to cameras.
    pub user_agent: String,
    /// Certificates (DER) an `https` camera's may chain to, besides the
    /// operating system's: a private authority.
    pub extra_roots: Vec<Vec<u8>>,
    /// Which addresses an HLS source's client may connect to (D238):
    /// `sources.hls_allow_private_targets` and this server's own listeners.
    pub policy: Policy,
}

impl Default for HttpClientConfig {
    fn default() -> Self {
        Self {
            default_stall_timeout: Duration::from_secs(15),
            user_agent: concat!("oxrtc/", env!("CARGO_PKG_VERSION")).to_owned(),
            extra_roots: Vec::new(),
            policy: Policy::default(),
        }
    }
}

/// Builds drivers for `http://` and `https://` sources.
#[derive(Debug, Clone)]
pub struct HttpFactory {
    default_stall_timeout: Duration,
    user_agent: HeaderValue,
    tls: Arc<Tls>,
    policy: Policy,
    /// The connections the HLS sources of this factory share.
    budget: Budget,
}

impl HttpFactory {
    /// A factory with this configuration. A `default_stall_timeout` outside
    /// the range `#timeout=N` accepts (1 s to 3600 s) is clamped into it, and
    /// a `user_agent` that is not a valid header value is replaced by the
    /// default one.
    pub fn new(config: HttpClientConfig) -> Self {
        let user_agent = HeaderValue::from_str(&config.user_agent).unwrap_or_else(|_| {
            tracing::warn!("invalid HTTP user agent in the configuration; using the default one");
            HeaderValue::from_static(concat!("oxrtc/", env!("CARGO_PKG_VERSION")))
        });
        Self {
            default_stall_timeout: config
                .default_stall_timeout
                .clamp(Duration::from_secs(1), Duration::from_secs(MAX_TIMEOUT_SECS)),
            user_agent,
            tls: Arc::new(Tls::new(config.extra_roots)),
            policy: config.policy,
            budget: Budget::default(),
        }
    }
}

impl HttpFactory {
    /// A reader of response bodies with this factory's `User-Agent` and
    /// trusted roots: the native sound transcode's WAV input (W5, D37).
    #[must_use]
    pub fn bodies(&self) -> Bodies {
        Bodies { user_agent: self.user_agent.clone(), tls: self.tls.clone() }
    }
}

/// How a [`Client`] is set up besides what its source's URL says.
#[derive(Clone)]
pub struct ClientOptions {
    /// The connection budget shared by every source of the process.
    pub budget: Budget,
    /// Time to connect and to receive a response head.
    pub header_timeout: Duration,
    /// How a name is looked up, for an embedder with its own DNS; `None` for
    /// the system's resolver. Whatever it answers is held to the address
    /// policy (D238), and it is asked once for each connection.
    pub resolver: Option<Resolver>,
}

/// A name lookup: a host and a port to the addresses they stand for. It runs
/// on the task that connects, so it answers from what it holds.
pub type Resolver = std::sync::Arc<dyn Fn(&str, u16) -> Vec<std::net::SocketAddr> + Send + Sync>;

impl std::fmt::Debug for ClientOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientOptions")
            .field("budget", &self.budget)
            .field("header_timeout", &self.header_timeout)
            .finish_non_exhaustive()
    }
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self { budget: Budget::default(), header_timeout: Duration::from_secs(10), resolver: None }
    }
}

impl HttpFactory {
    /// A client for the many URLs one source reads (an HLS playlist, its
    /// segments and keys): this factory's `User-Agent` and trusted roots, the
    /// source's credentials, `#header=` values, `#insecure`, `#fingerprint`,
    /// and `#timeout=N` as the longest silence in a body. `check` sees every
    /// URL before it is requested, redirects included.
    ///
    /// # Errors
    ///
    /// The source's options are not valid for an HTTP source.
    pub fn client(
        &self,
        spec: &SourceSpec,
        options: ClientOptions,
        check: Option<UrlCheck>,
    ) -> Result<Client, SpecError> {
        let target = target::parse(spec, self.default_stall_timeout)?;
        let config = client::ClientConfig {
            home: target.url.clone(),
            user_agent: self.user_agent.clone(),
            tls: self.tls.clone(),
            insecure: target.insecure,
            pin: target.pin.map(|pin| *pin.as_bytes()),
            headers: target.headers.clone(),
            budget: options.budget,
            header_timeout: options.header_timeout,
            policy: Policy { allow_private: self.policy.allow_private || target.allow_private, ..self.policy.clone() },
            stall_timeout: target.stall_timeout,
            check,
            resolver: options.resolver,
        };
        Client::new(config, target.creds).map_err(|e| SpecError::Invalid(e.to_string()))
    }
}

impl SourceFactory for HttpFactory {
    fn schemes(&self) -> &[&'static str] {
        &["http", "https", "httpx"]
    }

    fn build(&self, spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let target = target::parse(spec, self.default_stall_timeout)?;
        let hls = hls::HlsDriver::new(self.clone(), spec, target.url.clone(), target.stall_timeout)?;
        if spec.flag("hls") || hls::is_playlist_path(target.url.path()) {
            return Ok(Arc::new(hls));
        }
        Ok(Arc::new(HttpDriver::new(target, spec.redacted(), self.user_agent.clone(), self.tls.clone(), hls)))
    }
}
