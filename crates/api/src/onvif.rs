//! oxrtc as an ONVIF device on the API's listener, and on a listener of its
//! own (F18 OVC3, D199): `/onvif/` and `/onvif/{*rest}`, outside the API's
//! credential.
//!
//! An ONVIF client sends WS-Security or HTTP Digest, never the API's Bearer
//! or Basic credential, so these routes are mounted outside the middleware
//! (like [`crate::cors`]'s preflight and the login) and the device carries
//! authentication of its own ([`OnvifDevice`], implemented by the binary over
//! `oxrtc-onvif-server`). This crate never depends on a protocol crate: it
//! hands the device a request with its body read (at most
//! [`MAX_ONVIF_BODY`] bytes: the device answers a longer one `413` itself,
//! and a body that is not even that is refused here before it is read) and
//! writes what it answers.
//!
//! `onvif.listen` runs the same routes on a port of their own, with the limits
//! of an unauthenticated listener on the LAN: 64 connections, 16 per address,
//! 5 s for a request's head, 20 s for a request, 60 s of keep-alive.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::any;
use oxrtc_core::CancellationToken;
use tokio::net::TcpListener;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::timeout::TimeoutLayer;

use crate::OriginPolicy;
use crate::base_path::WrittenUri;
use crate::counted::PeerAddr;
use crate::listener::{ServeLimits, serve_with_limits};

/// The largest request body read for the device. It is the device's own
/// bound (go2rtc has none: a 2 MiB body is accepted, measured on 1.9.15).
pub const MAX_ONVIF_BODY: usize = 64 * 1024;
/// The device listener's deadline for one request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Most connections the device listener keeps open.
pub const LISTENER_CONNECTIONS: usize = 64;
/// Most connections one address keeps open on the device listener.
pub const LISTENER_CONNECTIONS_PER_IP: usize = 16;
/// How long the device listener waits for a request's head.
pub const LISTENER_HEAD_TIMEOUT: Duration = Duration::from_secs(5);
/// How long an idle connection of the device listener is kept.
pub const LISTENER_KEEP_ALIVE: Duration = Duration::from_secs(60);

/// What the device is told about a request besides the request itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnvifContext {
    /// The client's address, as the server counts it (the client a trusted
    /// proxy names, not the proxy).
    pub peer: Option<SocketAddr>,
    /// The address the request arrived on, when the listener knows it.
    pub local: Option<SocketAddr>,
    /// Whether the connection is TLS.
    pub secure: bool,
}

/// A request to the device, its body read in.
#[derive(Debug, Clone)]
pub struct OnvifRequest {
    /// The method.
    pub method: String,
    /// The request target, path and query, as the client wrote it.
    pub target: String,
    /// What of the target's path comes before `/onvif` (`api.base_path`), or
    /// empty: the addresses the device advertises start there.
    pub prefix: String,
    /// The headers that are text, names as the client wrote them.
    pub headers: Vec<(String, String)>,
    /// The body, at most [`MAX_ONVIF_BODY`] bytes.
    pub body: Bytes,
    /// Who sent it and where it arrived.
    pub context: OnvifContext,
}

/// What the device answers.
#[derive(Debug, Clone)]
pub struct OnvifResponse {
    /// The status.
    pub status: u16,
    /// The headers, `Content-Type` included.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Bytes,
}

/// oxrtc's ONVIF device, as the API sees it: a request with its body read in,
/// a response out. Authentication is the device's own.
pub trait OnvifDevice: Send + Sync + 'static {
    /// Answers `request`.
    fn handle(&self, request: OnvifRequest) -> OnvifResponse;
}

struct Route {
    device: Arc<dyn OnvifDevice>,
    local: Option<SocketAddr>,
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    let mut response = Response::new(Body::from(text));
    *response.status_mut() = status;
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    response
}

async fn device(State(route): State<Arc<Route>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let (peer, secure) = match parts.extensions.get::<ConnectInfo<PeerAddr>>() {
        Some(ConnectInfo(p)) => (p.addr, p.tls),
        None => (None, false),
    };
    let Ok(bytes) = axum::body::to_bytes(body, MAX_ONVIF_BODY + 1).await else {
        return plain(StatusCode::PAYLOAD_TOO_LARGE, "request body too large\n");
    };
    let headers = parts
        .headers
        .iter()
        .filter_map(|(name, value)| Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned())))
        .collect();
    // Under `api.base_path` the router saw the path without it.
    let written = parts.extensions.get::<WrittenUri>().map_or(&parts.uri, |original| &original.0);
    let prefix = written.path().strip_suffix(parts.uri.path()).unwrap_or_default().to_owned();
    let answered = route.device.handle(OnvifRequest {
        method: parts.method.to_string(),
        target: written.path_and_query().map_or_else(|| written.path().to_owned(), ToString::to_string),
        prefix,
        headers,
        body: bytes,
        context: OnvifContext { peer, local: route.local, secure },
    });
    let mut response = Response::new(Body::from(answered.body));
    *response.status_mut() = StatusCode::from_u16(answered.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    for (name, value) in &answered.headers {
        if let (Ok(name), Ok(value)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(value)) {
            response.headers_mut().append(name, value);
        }
    }
    // The device's answers are never cached or sniffed.
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert(HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
    response
}

/// The device's routes: `/onvif`, `/onvif/` and everything under it, for any
/// method (the device answers `405` itself), with their own limits. `local`
/// is the address of the listener they are mounted on, when it is known.
pub fn routes<S>(device_service: Arc<dyn OnvifDevice>, local: Option<SocketAddr>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    let route = Arc::new(Route { device: device_service, local });
    Router::new()
        .route("/onvif", any(device))
        .route("/onvif/", any(device))
        .route("/onvif/{*name}", any(device))
        .with_state(route)
        .layer(TimeoutLayer::with_status_code(StatusCode::REQUEST_TIMEOUT, REQUEST_TIMEOUT))
        .layer(RequestBodyLimitLayer::new(MAX_ONVIF_BODY))
}

/// The cross-site rule of the device's own listener: no ONVIF client sends
/// `Origin`, and a page of another server does not get to write here. On the
/// API's listener the API's own rule (`api.origin`) is the one.
async fn own_pages_only(request: Request, next: Next) -> Response {
    let writes = !matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if writes && !OriginPolicy::SameHostAndPort.allows(request.headers()) {
        return plain(StatusCode::FORBIDDEN, "origin not allowed\n");
    }
    next.run(request).await
}

/// The bounds of the device's own listener.
pub fn listener_limits() -> ServeLimits {
    ServeLimits {
        max_connections: LISTENER_CONNECTIONS,
        max_connections_per_ip: LISTENER_CONNECTIONS_PER_IP,
        idle_timeout: LISTENER_KEEP_ALIVE,
        first_byte_timeout: LISTENER_HEAD_TIMEOUT,
        head_timeout: LISTENER_HEAD_TIMEOUT,
        ..ServeLimits::default()
    }
}

/// Serves the device alone on `listener` (`onvif.listen`) until `cancel`.
pub async fn serve(
    listener: TcpListener,
    device_service: Arc<dyn OnvifDevice>,
    cancel: CancellationToken,
) -> io::Result<()> {
    serve_with_limits_of(listener, device_service, cancel, listener_limits()).await
}

/// [`serve`] with other bounds.
pub async fn serve_with_limits_of(
    listener: TcpListener,
    device_service: Arc<dyn OnvifDevice>,
    cancel: CancellationToken,
    limits: ServeLimits,
) -> io::Result<()> {
    let local = listener.local_addr().ok();
    let router: Router = routes(device_service, local)
        .layer(axum::middleware::from_fn(own_pages_only))
        .fallback(|| async { plain(StatusCode::NOT_FOUND, "not found\n") });
    serve_with_limits(listener, router, cancel, limits).await
}
