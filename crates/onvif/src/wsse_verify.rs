//! Checking a WS-Security `UsernameToken` against the device's credentials
//! (F18 OVA2): the window, the nonce cache, the refusals and the SOAP fault
//! each one becomes. Re-exported by [`crate::wsse`].

use std::collections::HashMap;

use base64::Engine as _;
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::clock::parse_xs_datetime;
use crate::fault::{Fault, Side, subcode};
use crate::wsse::{LENIENT, NONCE_CACHE_MAX, Password, Token, WINDOW_SECS, digest_bytes};

/// The accepted `Created` window around the verifier's own clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    /// How far in the past a `Created` may be, in seconds.
    pub past: i64,
    /// How far in the future.
    pub future: i64,
}

impl Default for Window {
    fn default() -> Self {
        Window { past: WINDOW_SECS, future: WINDOW_SECS }
    }
}

/// Why a token was refused. The wire never tells which: see
/// [`AuthFault::fault`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum AuthFault {
    /// No `Security` header at all.
    #[error("no security header")]
    NoToken,
    /// Wrong user or password.
    #[error("wrong user or password")]
    BadCredentials,
    /// `PasswordText` while the device accepts only digests.
    #[error("a plain-text password is not accepted")]
    TextNotAllowed,
    /// No password in the token.
    #[error("no password")]
    NoPassword,
    /// A digest with no nonce or no `Created`, or a time that is not one.
    #[error("malformed security header: {0}")]
    Malformed(&'static str),
    /// `Created` (or the timestamp) is outside the window.
    #[error("created time outside the accepted window")]
    Skew,
    /// A timestamp whose `Expires` has passed.
    #[error("timestamp expired")]
    Expired,
    /// A nonce already seen inside the window.
    #[error("nonce replayed")]
    Replay,
    /// The nonce cache is full of nonces still inside their window.
    #[error("nonce cache full")]
    CacheFull,
}

impl AuthFault {
    /// The SOAP fault a device answers: no detail of which check failed
    /// leaves the device, only the class (not authorized, invalid security,
    /// or a busy receiver).
    pub fn fault(self) -> Fault {
        let (side, code, reason) = match self {
            AuthFault::NoToken => (Side::Sender, subcode::NOT_AUTHORIZED, "Sender not Authorized"),
            AuthFault::Malformed(_) => {
                (Side::Sender, subcode::INVALID_SECURITY, "The security token could not be authenticated or authorized")
            }
            AuthFault::CacheFull => (Side::Receiver, subcode::ACTION, "Too many authentication attempts"),
            _ => (
                Side::Sender,
                subcode::FAILED_AUTHENTICATION,
                "The security token could not be authenticated or authorized",
            ),
        };
        Fault { side, subcode: Some(code.to_string()), reason: reason.to_string(), detail: None }
    }
}

/// Nonces seen inside the window, bounded. A full cache refuses a new nonce
/// ([`AuthFault::CacheFull`]) rather than forgetting an old one: dropping an
/// entry would let a recorded token be replayed.
#[derive(Debug)]
pub struct NonceCache {
    max: usize,
    /// nonce -> the Unix second after which a token carrying it is refused
    /// anyway (its `Created` plus the window), so the entry may go.
    seen: HashMap<Vec<u8>, i64>,
}

impl Default for NonceCache {
    fn default() -> Self {
        NonceCache::with_capacity(NONCE_CACHE_MAX)
    }
}

impl NonceCache {
    /// A cache of [`NONCE_CACHE_MAX`] entries.
    pub fn new() -> Self {
        NonceCache::default()
    }

    /// A cache of `max` entries.
    pub fn with_capacity(max: usize) -> Self {
        NonceCache { max, seen: HashMap::new() }
    }

    /// Entries held (expired ones included until a purge).
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// Whether it holds nothing.
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    /// Drops what is past its expiry at `now`.
    pub fn purge(&mut self, now: i64) {
        self.seen.retain(|_, expires| *expires >= now);
    }

    pub(crate) fn insert(&mut self, nonce: &[u8], expires: i64, now: i64) -> Result<(), AuthFault> {
        match self.seen.get(nonce) {
            Some(until) if *until >= now => return Err(AuthFault::Replay),
            Some(_) => {}
            None => {
                if self.seen.len() >= self.max {
                    self.purge(now);
                    if self.seen.len() >= self.max {
                        return Err(AuthFault::CacheFull);
                    }
                }
            }
        }
        self.seen.insert(nonce.to_vec(), expires);
        Ok(())
    }
}

fn ct_str(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

/// Checks `token` against the device's `expected_user` and
/// `expected_password`, at `now` (Unix seconds, the verifier's own clock).
///
/// Order, so that nothing is learnt without the password: the user and the
/// password (or the digest) are compared first, in constant time and without
/// a short circuit between the two; only then the `Created` window and the
/// timestamp; the nonce is recorded last, so a sender that does not know the
/// password cannot fill the cache. `allow_text` admits `PasswordText`.
pub fn verify(
    token: &Token,
    expected_user: &str,
    expected_password: &str,
    now: i64,
    window: Window,
    cache: &mut NonceCache,
    allow_text: bool,
) -> Result<(), AuthFault> {
    let user_ok = ct_str(&token.username, expected_user);
    let pass_ok = match &token.password {
        Password::Absent => return Err(AuthFault::NoPassword),
        Password::Text(p) => {
            if !allow_text {
                return Err(AuthFault::TextNotAllowed);
            }
            ct_str(p, expected_password)
        }
        Password::Digest(d) => {
            let (Some(nonce), Some(created)) = (&token.nonce, &token.created) else {
                return Err(AuthFault::Malformed("a digest needs a Nonce and a Created"));
            };
            let want = digest_bytes(&nonce.bytes, created, expected_password);
            let got = LENIENT.decode(d).unwrap_or_default();
            want.as_slice().ct_eq(got.as_slice()).into()
        }
    };
    if !(user_ok & pass_ok) {
        return Err(AuthFault::BadCredentials);
    }
    let created = match &token.created {
        Some(text) => Some(parse_xs_datetime(text).ok_or(AuthFault::Malformed("Created is not a date and time"))?),
        None => None,
    };
    if let Some(c) = created
        && (c < now.saturating_sub(window.past) || c > now.saturating_add(window.future))
    {
        return Err(AuthFault::Skew);
    }
    if let Some(ts) = &token.timestamp {
        if let Some(text) = &ts.created {
            let c = parse_xs_datetime(text).ok_or(AuthFault::Malformed("Timestamp Created is not a date and time"))?;
            if c > now.saturating_add(window.future) {
                return Err(AuthFault::Skew);
            }
        }
        if let Some(text) = &ts.expires {
            let e = parse_xs_datetime(text).ok_or(AuthFault::Malformed("Timestamp Expires is not a date and time"))?;
            if e.saturating_add(window.future) < now {
                return Err(AuthFault::Expired);
            }
        }
    }
    if let Some(nonce) = &token.nonce {
        let expires = created.unwrap_or(now).saturating_add(window.past);
        cache.insert(&nonce.bytes, expires, now)?;
    }
    Ok(())
}
