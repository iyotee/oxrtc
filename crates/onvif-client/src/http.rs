//! SOAP over HTTP(S) to one ONVIF device (`OVB1`): one envelope at a time,
//! over a reused connection, within bounded deadlines and a capped answer.
//!
//! A camera is treated as hostile, not as a well-behaved peer that merely
//! failed: an answer is read only up to [`MAX_BODY_BYTES`], a connect may
//! take [`CONNECT_TIMEOUT`] and a whole exchange [`TOTAL_TIMEOUT`] (go2rtc's
//! `pkg/onvif/client.go` sets its `http.Client` timeout to `time.Second *
//! 5000`, which lets a stalling device hold a source for 83 minutes; oxrtc
//! does not). At most [`MAX_IN_FLIGHT`] callers are admitted at a time for
//! one device; a later one is told the device is busy instead of queuing
//! without bound. Only one redirect is ever followed: a same-host upgrade
//! from `http` to `https` (a device that answers an ONVIF request with a
//! redirect to another host is not upgrading itself, it is attacking
//! whatever reads the `Location` header next).
//!
//! The authentication ladder and service discovery that turn a raw SOAP
//! answer into a typed one are not here: they need the SOAP/WS-Security
//! types of `OVA1`/`OVA2`, not landed yet. This module only moves bytes.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST, LOCATION, WWW_AUTHENTICATE};
use http::{HeaderValue, Request, Response};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::client::conn::http1::{self, SendRequest};
use hyper_util::rt::TokioIo;
use oxrtc_core::SourceError;
use oxrtc_core::spec::redact;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinHandle;
use url::{Position, Url};

use oxrtc_net::Tls;

/// Largest SOAP answer read from a device.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

/// A connect (TLS included) may take this long.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// A whole SOAP exchange, connect to the end of the body, may take this long.
pub const TOTAL_TIMEOUT: Duration = Duration::from_secs(15);

/// Callers admitted for one device at the same time; a later one is refused
/// at once ([`SourceError::Busy`]) rather than queued without bound.
pub const MAX_IN_FLIGHT: usize = 4;

/// The content type a SOAP envelope is sent and read as.
const SOAP_CONTENT_TYPE: &str = "application/soap+xml; charset=utf-8";

/// A device's answer, whatever its status: the ladder of `OVB1` needs the
/// head of a `401` (its `WWW-Authenticate` challenges) as much as a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// The HTTP status code.
    pub status: u16,
    /// Every `WWW-Authenticate` header value, in order.
    pub www_authenticate: Vec<String>,
    /// The body, at most [`MAX_BODY_BYTES`].
    pub body: Bytes,
}

impl Reply {
    /// The body of a 2xx answer, or the transport-level error of any other
    /// status: `404` is [`SourceError::Declined`], a `5xx` is
    /// [`SourceError::Busy`], a `401` is [`SourceError::Auth`] and another
    /// `4xx` is a [`SourceError::Protocol`]. (A SOAP fault that rides on a
    /// `500` is for the caller to read from the body before calling this.)
    ///
    /// # Errors
    /// As described above.
    pub fn into_body(self) -> Result<Bytes, SourceError> {
        match self.status {
            200..=299 => Ok(self.body),
            401 => Err(SourceError::Auth),
            404 => Err(SourceError::Declined(format!("HTTP {}", self.status))),
            500..=599 => Err(SourceError::Busy(format!("HTTP {}", self.status))),
            other => Err(SourceError::Protocol(format!("HTTP {other}"))),
        }
    }
}

/// Where a connection goes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    tls: bool,
    host: String,
    port: u16,
}

impl Origin {
    fn of(url: &Url) -> Result<Self, SourceError> {
        let tls = url.scheme() == "https";
        let host = match url.host() {
            Some(url::Host::Domain(name)) => name.to_owned(),
            Some(url::Host::Ipv4(ip)) => ip.to_string(),
            Some(url::Host::Ipv6(ip)) => ip.to_string(),
            None => return Err(SourceError::Protocol("a device URL without a host".into())),
        };
        let port = url.port_or_known_default().unwrap_or(if tls { 443 } else { 80 });
        Ok(Self { tls, host, port })
    }
}

/// An open connection: the request sender, and the task driving it, ended
/// with the connection.
struct Conn {
    origin: Origin,
    sender: SendRequest<Full<Bytes>>,
    task: JoinHandle<()>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Mutable session state, held one caller at a time by the transport's
/// internal lock so that only one SOAP exchange is ever in flight on the
/// device's one connection.
struct Session {
    url: Url,
    conn: Option<Conn>,
    /// Whether the one allowed `http` to `https` upgrade has already run:
    /// a second one is refused, same host or not.
    upgraded: bool,
}

/// One ONVIF device's SOAP transport: `post` is safe to call concurrently
/// (up to [`MAX_IN_FLIGHT`] at a time); the exchanges themselves are
/// serialized on the device's single reused connection.
pub struct SoapTransport {
    session: Mutex<Session>,
    admission: Semaphore,
    tls: Arc<Tls>,
    /// `#insecure`: no check of the certificate, as the RTSPS source allows
    /// (`SOURCES.md`).
    insecure: bool,
}

fn unreachable(why: impl std::fmt::Display) -> SourceError {
    SourceError::Unreachable(redact(&why.to_string()))
}

impl SoapTransport {
    /// A transport to the device at `base` (its `GetServices`/device service
    /// address, or the default path a caller has already appended).
    #[must_use]
    pub fn new(base: Url, tls: Arc<Tls>, insecure: bool) -> Self {
        Self {
            session: Mutex::new(Session { url: base, conn: None, upgraded: false }),
            admission: Semaphore::new(MAX_IN_FLIGHT),
            tls,
            insecure,
        }
    }

    /// Posts one SOAP envelope to `path` (empty to reuse the current one)
    /// with the given `SOAPAction`, and returns the device's answer body,
    /// capped at [`MAX_BODY_BYTES`]; a non-2xx status is an error
    /// ([`Reply::into_body`]).
    ///
    /// Refuses at once with [`SourceError::Busy`] when [`MAX_IN_FLIGHT`]
    /// exchanges are already admitted; otherwise bounds the whole exchange
    /// to [`TOTAL_TIMEOUT`].
    ///
    /// # Errors
    /// See above and [`SoapTransport::send`].
    pub async fn post(&self, path: &str, soap_action: &str, envelope: Bytes) -> Result<Bytes, SourceError> {
        self.send(path, soap_action, envelope, None).await?.into_body()
    }

    /// Like [`SoapTransport::post`], but returns the answer whatever its
    /// status, and adds an `Authorization` header when one is given (the
    /// HTTP Digest/Basic layer of the ladder, [`crate::httpauth`]). The
    /// admission limit, the deadline, the answer cap and the redirect policy
    /// are the same.
    ///
    /// # Errors
    /// [`SourceError::Busy`] when [`MAX_IN_FLIGHT`] exchanges are already
    /// admitted, [`SourceError::Unreachable`] on a transport failure or the
    /// deadline, [`SourceError::Protocol`] on an answer over the cap or a
    /// refused redirect.
    pub async fn send(
        &self,
        path: &str,
        soap_action: &str,
        envelope: Bytes,
        authorization: Option<HeaderValue>,
    ) -> Result<Reply, SourceError> {
        let _permit = self
            .admission
            .try_acquire()
            .map_err(|_| SourceError::Busy(format!("{MAX_IN_FLIGHT} requests already in flight")))?;
        tokio::time::timeout(TOTAL_TIMEOUT, self.exchange(path, soap_action, envelope, authorization))
            .await
            .map_err(|_| unreachable(format!("no answer within {}s", TOTAL_TIMEOUT.as_secs())))?
    }

    /// The request-target (path and query) the next exchange will use, for
    /// the digest `uri` of an HTTP authentication answer.
    pub async fn target(&self, path: &str) -> Result<String, SourceError> {
        let session = self.session.lock().await;
        let url = if path.is_empty() {
            session.url.clone()
        } else {
            session.url.join(path).map_err(|_| SourceError::Protocol("not a URL path".into()))?
        };
        Ok(url[Position::BeforePath..Position::AfterQuery].to_owned())
    }

    async fn exchange(
        &self,
        path: &str,
        soap_action: &str,
        envelope: Bytes,
        authorization: Option<HeaderValue>,
    ) -> Result<Reply, SourceError> {
        let mut session = self.session.lock().await;
        if !path.is_empty() {
            session.url = session.url.join(path).map_err(|_| SourceError::Protocol("not a URL path".into()))?;
        }
        let mut redirected = false;
        loop {
            let reused = Self::ensure_connection(&mut session, &self.tls, self.insecure).await?;
            let request = Self::request(&session.url, soap_action, envelope.clone(), authorization.clone())?;
            let Some(conn) = session.conn.as_mut() else {
                return Err(unreachable("no connection"));
            };
            let sent = async {
                conn.sender.ready().await?;
                conn.sender.send_request(request).await
            }
            .await;
            let response = match sent {
                Ok(response) => response,
                // A kept-alive connection the device closed meanwhile: once, on a new one.
                Err(_) if reused => {
                    session.conn = None;
                    continue;
                }
                Err(error) => {
                    session.conn = None;
                    return Err(unreachable(error));
                }
            };
            if response.status().is_redirection()
                && let Some(location) = response.headers().get(LOCATION)
            {
                if redirected || session.upgraded {
                    return Err(SourceError::Protocol("a second redirect, refused".into()));
                }
                Self::follow_upgrade_only(&mut session, location)?;
                redirected = true;
                continue;
            }
            return Self::read_capped(response).await;
        }
    }

    /// The device's connection: the open one, or a new one, dialled within
    /// [`CONNECT_TIMEOUT`]. Whether it was reused.
    async fn ensure_connection(session: &mut Session, tls: &Arc<Tls>, insecure: bool) -> Result<bool, SourceError> {
        let origin = Origin::of(&session.url)?;
        if session.conn.as_ref().is_some_and(|c| c.origin == origin && !c.sender.is_closed()) {
            return Ok(true);
        }
        session.conn = None;
        let tcp = oxrtc_net::connect(&origin.host, origin.port, CONNECT_TIMEOUT).await.map_err(unreachable)?;
        let _ = tcp.set_nodelay(true);
        session.conn = Some(if origin.tls {
            let secured = tls.handshake(&origin.host, !insecure, tcp, CONNECT_TIMEOUT).await.map_err(unreachable)?;
            Self::handshake(origin, secured).await?
        } else {
            Self::handshake(origin, tcp).await?
        });
        Ok(false)
    }

    async fn handshake<I>(origin: Origin, io: I) -> Result<Conn, SourceError>
    where
        I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        // ONVIF devices answer the same sloppy HTTP as webcams: bad headers
        // are dropped, not fatal, and an HTTP/1.0 body ends with the socket.
        let (sender, connection) = http1::Builder::new()
            .ignore_invalid_headers_in_responses(true)
            .allow_spaces_after_header_name_in_responses(true)
            .allow_obsolete_multiline_headers_in_responses(true)
            .handshake(TokioIo::new(io))
            .await
            .map_err(unreachable)?;
        let task = tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(Conn { origin, sender, task })
    }

    fn request(
        url: &Url,
        soap_action: &str,
        body: Bytes,
        authorization: Option<HeaderValue>,
    ) -> Result<Request<Full<Bytes>>, SourceError> {
        let path = url[Position::BeforePath..Position::AfterQuery].to_owned();
        let mut host = url.host_str().unwrap_or_default().to_owned();
        if let Some(port) = url.port() {
            host.push_str(&format!(":{port}"));
        }
        let mut builder = Request::builder()
            .method("POST")
            .uri(&path)
            .header(HOST, host)
            .header(ACCEPT, SOAP_CONTENT_TYPE)
            .header(CONTENT_TYPE, SOAP_CONTENT_TYPE)
            .header("SOAPAction", soap_action);
        if let Some(mut value) = authorization {
            value.set_sensitive(true);
            builder = builder.header(AUTHORIZATION, value);
        }
        builder
            .body(Full::new(body))
            .map_err(|_| SourceError::Protocol("a SOAP request this client cannot build".into()))
    }

    /// Follows `location` only when it is the same host upgrading from
    /// `http` to `https`; anything else (another host, another scheme, a
    /// second attempt) is refused.
    fn follow_upgrade_only(session: &mut Session, location: &HeaderValue) -> Result<(), SourceError> {
        let text = location.to_str().map_err(|_| SourceError::Protocol("a redirect that is not text".into()))?;
        let next = session.url.join(text).map_err(|_| SourceError::Protocol("a redirect to an invalid URL".into()))?;
        let before = Origin::of(&session.url)?;
        let after = Origin::of(&next)?;
        if before.host != after.host || before.tls || !after.tls {
            return Err(SourceError::Protocol(
                "a redirect that is not an http-to-https upgrade of the same host, refused".into(),
            ));
        }
        session.url = next;
        session.upgraded = true;
        session.conn = None;
        Ok(())
    }

    /// The answer, its body bounded by [`MAX_BODY_BYTES`]; mapping a status
    /// to an error is [`Reply::into_body`]'s, so that the ladder can read the
    /// head of a `401` and the SOAP fault of a `500`.
    async fn read_capped(response: Response<Incoming>) -> Result<Reply, SourceError> {
        let status = response.status().as_u16();
        let www_authenticate = response
            .headers()
            .get_all(WWW_AUTHENTICATE)
            .iter()
            .filter_map(|value| value.to_str().ok().map(str::to_owned))
            .collect();
        let mut body = response.into_body();
        let mut data = Vec::new();
        loop {
            match body.frame().await {
                None => break,
                Some(Err(error)) => return Err(unreachable(error)),
                Some(Ok(frame)) => {
                    if let Ok(chunk) = frame.into_data() {
                        if data.len() + chunk.len() > MAX_BODY_BYTES {
                            return Err(SourceError::Protocol(format!("an answer over {MAX_BODY_BYTES} bytes")));
                        }
                        data.extend_from_slice(&chunk);
                    }
                }
            }
        }
        Ok(Reply { status, www_authenticate, body: Bytes::from(data) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_scheme_host_and_port() {
        let origin = |raw: &str| Origin::of(&Url::parse(raw).unwrap()).unwrap();
        assert_eq!(origin("http://cam/x"), Origin { tls: false, host: "cam".into(), port: 80 });
        assert_eq!(origin("https://cam/x"), Origin { tls: true, host: "cam".into(), port: 443 });
        assert_eq!(origin("http://[::1]:8080/x").host, "::1");
        assert_ne!(origin("http://cam/x"), origin("https://cam/x"));
    }

    #[test]
    fn an_upgrade_must_stay_on_the_same_host_and_go_to_https() {
        let mut session =
            Session { url: Url::parse("http://cam/onvif/device_service").unwrap(), conn: None, upgraded: false };
        let same_host_https = HeaderValue::from_static("https://cam/onvif/device_service");
        SoapTransport::follow_upgrade_only(&mut session, &same_host_https).unwrap();
        assert!(session.upgraded);
        assert_eq!(session.url.as_str(), "https://cam/onvif/device_service");

        let mut other_host =
            Session { url: Url::parse("http://cam/onvif/device_service").unwrap(), conn: None, upgraded: false };
        let elsewhere = HeaderValue::from_static("https://attacker.example/onvif/device_service");
        assert!(SoapTransport::follow_upgrade_only(&mut other_host, &elsewhere).is_err());

        let mut not_an_upgrade =
            Session { url: Url::parse("http://cam/onvif/device_service").unwrap(), conn: None, upgraded: false };
        let same_scheme = HeaderValue::from_static("http://cam/other_service");
        assert!(SoapTransport::follow_upgrade_only(&mut not_an_upgrade, &same_scheme).is_err());
    }

    #[test]
    fn a_redirect_once_already_on_https_is_refused_whatever_upgraded_says() {
        // `exchange` is the one that checks `session.upgraded` before ever
        // calling here; this proves the pure check refuses on its own too,
        // since there is no `http` left to upgrade from.
        let mut session =
            Session { url: Url::parse("https://cam/onvif/device_service").unwrap(), conn: None, upgraded: true };
        let value = HeaderValue::from_static("https://cam/onvif/device_service");
        assert!(SoapTransport::follow_upgrade_only(&mut session, &value).is_err());
    }
}
