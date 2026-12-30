//! The device service core (F18 OVC1, OVC3): one HTTP request in, one HTTP
//! response out, no socket and no clock of its own.
//!
//! The operation is chosen by the namespace and local name of the body's
//! first element ([`oxrtc_onvif::soap::Envelope::operation`]), never by the
//! URL path, so every sub-URL of `/onvif/` answers as go2rtc's does (any
//! path, measured on 1.9.15) while the services stay advertised at their
//! usual paths. An unknown operation is a SOAP fault (go2rtc answers HTTP
//! 400 `text/plain` `unsupported operation`); the body is bounded (go2rtc
//! accepts 2 MiB); a request is answered in the SOAP version it came in
//! (go2rtc answers a 1.1 request with a 1.2 envelope, measured).

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use oxrtc_onvif::device_sys::DiscoveryMode;
use oxrtc_onvif::fault::{Fault, Side, subcode};
use oxrtc_onvif::soap::{Envelope, EnvelopeBuilder, Version};
use oxrtc_onvif::xml::QName;

use crate::auth::{Attempt, AuthConfig, Authenticator, Denied, Verdict};
use crate::limits::Limits;

/// One HTTP request, as the device reads it.
#[derive(Debug, Clone, Default)]
pub struct Request {
    /// The method (`POST`, `GET`).
    pub method: String,
    /// The request target: path and query.
    pub target: String,
    /// The path the whole server is mounted under (`api.base_path`), or empty:
    /// the addresses the device advertises start there.
    pub prefix: String,
    /// The headers, names in any case.
    pub headers: Vec<(String, String)>,
    /// The body, at most [`Limits::max_body`] bytes are read.
    pub body: Vec<u8>,
    /// The peer's address.
    pub peer: Option<IpAddr>,
    /// The address the request arrived on.
    pub local: Option<SocketAddr>,
    /// Whether it came over TLS.
    pub secure: bool,
}

impl Request {
    /// The first header named `name`, in any case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// One HTTP response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The status.
    pub status: u16,
    /// The `Content-Type`.
    pub content_type: String,
    /// The body.
    pub body: Vec<u8>,
    /// Further headers (`WWW-Authenticate`, `Retry-After`, `Allow`).
    pub headers: Vec<(String, String)>,
}

impl Response {
    fn text(status: u16, text: &str) -> Response {
        Response {
            status,
            content_type: "text/plain; charset=utf-8".to_string(),
            body: text.as_bytes().to_vec(),
            headers: Vec::new(),
        }
    }
}

/// What time it is, in Unix seconds: injected so that the tests own the
/// clock.
pub trait Clock: Send + Sync + std::fmt::Debug {
    /// Seconds since 1970-01-01T00:00:00Z.
    fn now(&self) -> i64;
}

/// The system clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
    }
}

/// What the device says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// `onvif.manufacturer`.
    pub manufacturer: String,
    /// `onvif.model`.
    pub model: String,
    /// The firmware: the release.
    pub firmware: String,
    /// A serial that does not change when the address does (go2rtc answers
    /// its `Host` header as the serial, measured: `127.0.0.1:1984`).
    pub serial: String,
    /// The hardware id.
    pub hardware_id: String,
    /// The name scope, `onvif.name`.
    pub name: String,
    /// The location scope, `onvif.location`, when set.
    pub location: Option<String>,
}

impl Default for Identity {
    fn default() -> Self {
        Self {
            manufacturer: "oxrtc".to_string(),
            model: "oxrtc".to_string(),
            firmware: "0".to_string(),
            serial: "0".to_string(),
            hardware_id: "oxrtc".to_string(),
            name: "oxrtc".to_string(),
            location: None,
        }
    }
}

/// How a device is built.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// What it says it is.
    pub identity: Identity,
    /// How it authenticates.
    pub auth: AuthConfig,
    /// Its bounds.
    pub limits: Limits,
    /// `onvif.host`: the host the services are advertised under, instead of
    /// the one the caller used.
    pub host: Option<String>,
    /// `onvif.scopes`: scopes the operator adds.
    pub scopes: Vec<String>,
}

/// oxrtc as an ONVIF device.
#[derive(Debug)]
pub struct DeviceService {
    pub(crate) settings: Settings,
    pub(crate) auth: Authenticator,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) discovery: Mutex<DiscoveryMode>,
}

/// A fault of `side` with ONVIF subcode `code`.
pub(crate) fn fault(side: Side, code: &str, reason: &str) -> Fault {
    Fault { side, subcode: Some(code.to_string()), reason: reason.to_string(), detail: None }
}

fn content_type(version: Version) -> String {
    match version {
        Version::V11 => "text/xml; charset=utf-8".to_string(),
        Version::V12 => "application/soap+xml; charset=utf-8".to_string(),
    }
}

fn fault_response(version: Version, status: u16, fault: &Fault) -> Response {
    Response {
        status,
        content_type: content_type(version),
        body: fault.build(version).into_bytes(),
        headers: Vec::new(),
    }
}

impl DeviceService {
    /// A device with `settings`, reading time from `clock`.
    pub fn new(settings: Settings, clock: Arc<dyn Clock>) -> Self {
        let auth = Authenticator::new(settings.auth.clone(), &settings.limits);
        Self { settings, auth, clock, discovery: Mutex::new(DiscoveryMode::Discoverable) }
    }

    /// The device's authentication.
    pub fn authenticator(&self) -> &Authenticator {
        &self.auth
    }

    /// Whether the device answers WS-Discovery probes (`SetDiscoveryMode`).
    pub fn discoverable(&self) -> bool {
        *self.discovery.lock().unwrap_or_else(PoisonError::into_inner) == DiscoveryMode::Discoverable
    }

    /// Answers `request`.
    pub fn handle(&self, request: &Request) -> Response {
        match request.method.as_str() {
            "POST" => self.soap(request),
            "GET" | "HEAD" => Response::text(
                200,
                "oxrtc ONVIF device endpoint: POST a SOAP 1.1 or 1.2 envelope (Content-Type application/soap+xml).\n",
            ),
            _ => {
                let mut r = Response::text(405, "method not allowed\n");
                r.headers.push(("Allow".to_string(), "GET, HEAD, POST".to_string()));
                r
            }
        }
    }

    fn soap(&self, request: &Request) -> Response {
        let guess = request
            .header("content-type")
            .and_then(oxrtc_onvif::soap::Version::from_content_type)
            .unwrap_or(Version::V12);
        if request.body.len() > self.settings.limits.max_body {
            return Response::text(413, "request body too large\n");
        }
        let envelope = match Envelope::parse(&request.body, self.settings.limits.xml) {
            Ok(e) => e,
            Err(_) => {
                // No operation to name, so nothing is open to this caller: an
                // unsigned request (curl's `--digest` probes with an empty
                // body) is told how to sign, not that its body is wrong.
                let none = QName { ns: None, local: String::new() };
                let attempt = Attempt {
                    operation: &none,
                    header: &[],
                    authorization: request.header("authorization"),
                    method: &request.method,
                    target: &request.target,
                    peer: request.peer,
                    now: self.clock.now(),
                };
                if let Verdict::Denied(denied) = self.auth.check(&attempt) {
                    return denied_response(guess, &denied);
                }
                return fault_response(
                    guess,
                    400,
                    &fault(Side::Sender, subcode::INVALID_ARG_VAL, "The request is not a SOAP envelope"),
                );
            }
        };
        let version = envelope.version;
        let attempt = Attempt {
            operation: &envelope.operation,
            header: &envelope.header,
            authorization: request.header("authorization"),
            method: &request.method,
            target: &request.target,
            peer: request.peer,
            now: self.clock.now(),
        };
        if let Verdict::Denied(denied) = self.auth.check(&attempt) {
            return denied_response(version, &denied);
        }
        match self.dispatch(request, &envelope) {
            Ok(body) => Response {
                status: 200,
                content_type: content_type(version),
                body: EnvelopeBuilder::new(version).body_fragment(body).build().into_bytes(),
                headers: Vec::new(),
            },
            Err(f) => fault_response(version, f.http_status(), &f),
        }
    }
}

fn denied_response(version: Version, denied: &Denied) -> Response {
    let mut response = fault_response(version, denied.status, &denied.fault);
    for challenge in &denied.challenges {
        response.headers.push(("WWW-Authenticate".to_string(), challenge.clone()));
    }
    if let Some(seconds) = denied.retry_after {
        response.headers.push(("Retry-After".to_string(), seconds.to_string()));
    }
    response
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
