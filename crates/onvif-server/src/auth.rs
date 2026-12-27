//! The device's own authentication (F18 OVC3, D199): who may call which
//! operation of oxrtc's ONVIF device.
//!
//! An ONVIF client sends WS-Security (`UsernameToken`, what Home Assistant's
//! library does) or HTTP Digest (RFC 7616), sometimes Basic; it never sends
//! the API's Bearer token. So the device carries a credential of its own and
//! is mounted outside the API's middleware. Any ONE of the schemes the
//! request carries is enough. The operations ONVIF's Core specification
//! lets a client call before it has authenticated answer without one
//! ([`is_pre_auth`]); every other operation, the list of the streams
//! included, needs the credential - go2rtc's `GetProfiles` lists every
//! stream name to anyone.
//!
//! What a guesser learns is bounded: the answer to a wrong credential names
//! nothing of which part failed; ten failed attempts from one address group
//! in a minute are answered `429` for a minute ([`FailureLimiter`]); a
//! replayed WS-Security nonce and a replayed Digest `nc` are failures too.

use std::fmt;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use base64::Engine;
use oxrtc_onvif::fault::{Fault, Side, subcode};
use oxrtc_onvif::tree::Node;
use oxrtc_onvif::writer::ns;
use oxrtc_onvif::wsse::{AuthFault, NonceCache, Token, Window, verify};
use oxrtc_onvif::xml::QName;
use subtle::ConstantTimeEq;

use crate::digest::{self, DigestTable};
use crate::limits::{FailureLimiter, Limits};

/// The longest `Authorization: Basic` header read.
const MAX_BASIC: usize = 512;

/// A user name and its password. The password never reaches a log or a
/// `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential {
    /// The user name.
    pub username: String,
    /// The password.
    pub password: String,
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credential").field("username", &self.username).finish_non_exhaustive()
    }
}

/// How the device authenticates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthConfig {
    /// The credential; `None` leaves the device open (the binary refuses to
    /// start that way unless `api.allow_unauthenticated` says so).
    pub credential: Option<Credential>,
    /// Whether WS-Security `PasswordText` is accepted (`onvif.allow_password_text`):
    /// some clients send nothing else.
    pub allow_password_text: bool,
    /// Whether HTTP Basic is accepted: some NVRs send it first.
    pub allow_basic: bool,
    /// The Digest realm.
    pub realm: String,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self { credential: None, allow_password_text: true, allow_basic: true, realm: "oxrtc".to_string() }
    }
}

/// Which scheme let a request in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// WS-Security `UsernameToken`.
    WsSecurity,
    /// HTTP Digest.
    Digest,
    /// HTTP Basic.
    Basic,
}

/// What the device answers a request it refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied {
    /// The HTTP status: `401` with a challenge, `400` or `500` as the fault
    /// says, `429` for a blocked address.
    pub status: u16,
    /// The SOAP fault the body carries.
    pub fault: Fault,
    /// The `WWW-Authenticate` header values (a `401` only).
    pub challenges: Vec<String>,
    /// The `Retry-After` seconds (a `429` only).
    pub retry_after: Option<u64>,
}

/// The decision on one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The device has no credential: everything is open.
    Open,
    /// An operation anyone may call.
    PreAuth,
    /// The credential was right.
    Granted(Scheme),
    /// Refused.
    Denied(Denied),
}

/// One request, as authentication reads it.
#[derive(Debug, Clone, Copy)]
pub struct Attempt<'a> {
    /// The operation the body names.
    pub operation: &'a QName,
    /// The envelope's header blocks.
    pub header: &'a [Node],
    /// The `Authorization` header, when there is one.
    pub authorization: Option<&'a str>,
    /// The HTTP method.
    pub method: &'a str,
    /// The request target (path and query).
    pub target: &'a str,
    /// The peer's address.
    pub peer: Option<IpAddr>,
    /// Now, in Unix seconds.
    pub now: i64,
}

/// Whether `operation` is one ONVIF's Core specification lets a client call
/// before it has authenticated (its access class `PRE_AUTH`): the clock, the
/// list of services and their capabilities, the capabilities, the WSDL
/// address - and nothing more. The `GetServiceCapabilities` of every service
/// is one of them.
pub fn is_pre_auth(operation: &QName) -> bool {
    let Some(namespace) = operation.ns.as_deref() else { return false };
    match operation.local.as_str() {
        "GetSystemDateAndTime" | "GetServices" | "GetCapabilities" | "GetWsdlUrl" => namespace == ns::TDS,
        "GetServiceCapabilities" => [ns::TDS, ns::TRT, ns::TR2, ns::TIMG, ns::TPTZ, ns::TEV].contains(&namespace),
        _ => false,
    }
}

/// The device's authentication: its credential, its nonce caches and its
/// limiter.
#[derive(Debug)]
pub struct Authenticator {
    config: AuthConfig,
    /// The credential in force: the one the device started with until
    /// [`Authenticator::set_credential`] says another (F22RL3: the API's
    /// own pair, which the device falls back to, rotates while it serves).
    credential: RwLock<Option<Arc<Credential>>>,
    nonces: Mutex<NonceCache>,
    digest: DigestTable,
    limiter: FailureLimiter,
}

fn denied(status: u16, fault: Fault, challenges: Vec<String>) -> Verdict {
    Verdict::Denied(Denied { status, fault, challenges, retry_after: None })
}

impl Authenticator {
    /// An authenticator with the bounds of `limits`.
    pub fn new(config: AuthConfig, limits: &Limits) -> Self {
        let digest = DigestTable::new(&config.realm, limits);
        Self {
            credential: RwLock::new(config.credential.clone().map(Arc::new)),
            config,
            nonces: Mutex::new(NonceCache::with_capacity(oxrtc_onvif::wsse::NONCE_CACHE_MAX)),
            digest,
            limiter: FailureLimiter::new(limits),
        }
    }

    /// The configuration it started with (its `credential` is the first
    /// one: [`Authenticator::credential`] is the one in force).
    pub fn config(&self) -> &AuthConfig {
        &self.config
    }

    /// The credential in force now.
    pub fn credential(&self) -> Option<Arc<Credential>> {
        self.credential.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Makes `credential` the one every request from now on is judged by;
    /// a request already being judged keeps the one it began with. Nonces
    /// already issued are checked against the new one, so a Digest exchange
    /// in flight fails once and starts again.
    pub fn set_credential(&self, credential: Option<Credential>) {
        *self.credential.write().unwrap_or_else(PoisonError::into_inner) = credential.map(Arc::new);
    }

    /// Whether the device has a credential at all.
    pub fn is_open(&self) -> bool {
        self.credential().is_none()
    }

    fn challenges(&self, peer: Option<IpAddr>, now: i64, stale: bool) -> Vec<String> {
        let mut out = self.digest.challenge(peer, now, stale);
        if self.config.allow_basic {
            out.push(format!("Basic realm=\"{}\", charset=\"UTF-8\"", self.config.realm));
        }
        out
    }

    /// The decision on `attempt`.
    pub fn check(&self, attempt: &Attempt<'_>) -> Verdict {
        let Some(credential) = self.credential() else { return Verdict::Open };
        let credential = &*credential;
        if is_pre_auth(attempt.operation) {
            return Verdict::PreAuth;
        }
        let (peer, now) = (attempt.peer, attempt.now);
        if let Err(retry) = self.limiter.check(peer, now) {
            return Verdict::Denied(Denied {
                status: 429,
                fault: Fault {
                    side: Side::Receiver,
                    subcode: Some(subcode::ACTION.to_string()),
                    reason: "Too many authentication attempts".to_string(),
                    detail: None,
                },
                challenges: Vec::new(),
                retry_after: Some(retry),
            });
        }
        let mut stale = false;
        // The fault of a guess, and whether it was WS-Security's.
        let mut guessed: Option<(Fault, bool)> = None;
        // WS-Security first: what the clients of the ONVIF libraries send.
        match Token::from_header(attempt.header) {
            Some(Ok(token)) => {
                let result = {
                    let mut cache = self.nonces.lock().unwrap_or_else(PoisonError::into_inner);
                    verify(
                        &token,
                        &credential.username,
                        &credential.password,
                        now,
                        Window::default(),
                        &mut cache,
                        self.config.allow_password_text,
                    )
                };
                match result {
                    Ok(()) => return self.granted(Scheme::WsSecurity, peer),
                    // A full nonce cache after a right password is the
                    // device's trouble, not a guess: no failure is counted.
                    Err(AuthFault::CacheFull) => return denied(500, AuthFault::CacheFull.fault(), Vec::new()),
                    Err(fault) => guessed = Some((fault.fault(), true)),
                }
            }
            Some(Err(_)) => {
                guessed = Some((AuthFault::Malformed("the security header could not be read").fault(), true));
            }
            None => {}
        }
        if let Some(header) = attempt.authorization {
            match scheme_of(header) {
                Some(Scheme::Digest) => {
                    let request = digest::Request { header, method: attempt.method, target: attempt.target, peer, now };
                    match self.digest.verify(&request, &credential.username, &credential.password) {
                        digest::Outcome::Granted => return self.granted(Scheme::Digest, peer),
                        digest::Outcome::Stale => stale = true,
                        digest::Outcome::Rejected => {
                            guessed.get_or_insert_with(|| (AuthFault::BadCredentials.fault(), false));
                        }
                    }
                }
                Some(Scheme::Basic) if self.config.allow_basic => {
                    if basic_matches(header, credential) {
                        return self.granted(Scheme::Basic, peer);
                    }
                    guessed.get_or_insert_with(|| (AuthFault::BadCredentials.fault(), false));
                }
                _ => {}
            }
        }
        if let Some((fault, via_ws)) = guessed {
            let blocked = self.limiter.failed(peer, now);
            if blocked {
                tracing::warn!("onvif: too many failed authentications from {}; refusing it for a while", show(peer));
            }
            // A WS-Security failure is a SOAP fault (HTTP 400, the binding's
            // Sender); a failed HTTP credential is a `401` that offers the
            // schemes again.
            return if !via_ws {
                denied(401, fault, self.challenges(peer, now, false))
            } else {
                let status = fault.http_status();
                denied(status, fault, Vec::new())
            };
        }
        // Nothing presented, or a right Digest answer on an old nonce: not a
        // guess, so not counted; the client is asked again.
        let fault = AuthFault::NoToken.fault();
        denied(401, fault, self.challenges(peer, now, stale))
    }

    fn granted(&self, scheme: Scheme, peer: Option<IpAddr>) -> Verdict {
        self.limiter.succeeded(peer);
        Verdict::Granted(scheme)
    }
}

fn show(peer: Option<IpAddr>) -> String {
    peer.map_or_else(|| "an unknown address".to_string(), |p| p.to_string())
}

fn scheme_of(header: &str) -> Option<Scheme> {
    let (scheme, _) = header.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("digest") {
        Some(Scheme::Digest)
    } else if scheme.eq_ignore_ascii_case("basic") {
        Some(Scheme::Basic)
    } else {
        None
    }
}

/// Whether a `Basic` header carries the credential: both halves compared in
/// constant time, without a short circuit between them.
fn basic_matches(header: &str, credential: &Credential) -> bool {
    if header.len() > MAX_BASIC {
        return false;
    }
    let Some((_, encoded)) = header.split_once(' ') else { return false };
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(encoded.trim()) else { return false };
    let Ok(text) = String::from_utf8(raw) else { return false };
    let Some((user, password)) = text.split_once(':') else { return false };
    let user_ok: bool = user.as_bytes().ct_eq(credential.username.as_bytes()).into();
    let pass_ok: bool = password.as_bytes().ct_eq(credential.password.as_bytes()).into();
    user_ok & pass_ok
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
