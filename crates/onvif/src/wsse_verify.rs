//! Checking a WS-Security `UsernameToken` against the device's credentials
//! (F18 OVA2): the window, the nonce cache, the refusals and the SOAP fault
//! each one becomes. Re-exported by [`crate::wsse`].

use std::collections::{BTreeSet, HashMap};

use base64::Engine as _;
use sha1::{Digest as _, Sha1};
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
    /// A nonce already seen inside the window, or a token as old as one the
    /// cache has had to forget, which it cannot tell from a replay.
    #[error("nonce replayed")]
    Replay,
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
            _ => (
                Side::Sender,
                subcode::FAILED_AUTHENTICATION,
                "The security token could not be authenticated or authorized",
            ),
        };
        Fault { side, subcode: Some(code.to_string()), reason: reason.to_string(), detail: None }
    }
}

/// Nonces seen inside the window, bounded. Only a token that passed the
/// password check is recorded, so what fills it is a client that calls often,
/// and that client is never refused for it: a full cache forgets the entry
/// that expires first and from then on refuses every token no younger than
/// that one. A recorded token therefore cannot be replayed, forgotten or not
/// (its `Created` is under the digest), and the window narrows only for as
/// long as more than [`NONCE_CACHE_MAX`] calls fit in it.
#[derive(Debug)]
pub struct NonceCache {
    max: usize,
    /// SHA-1 of a nonce -> the Unix second after which a token carrying it is
    /// refused anyway (its `Created` plus the window), so the entry may go.
    seen: HashMap<[u8; 20], i64>,
    /// The same entries, the first to expire first.
    order: BTreeSet<(i64, [u8; 20])>,
    /// The latest expiry of an entry forgotten before its time.
    floor: i64,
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

    /// A cache of `max` entries (at least one).
    pub fn with_capacity(max: usize) -> Self {
        NonceCache { max: max.max(1), seen: HashMap::new(), order: BTreeSet::new(), floor: i64::MIN }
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
        while let Some(&(expires, key)) = self.order.first() {
            if expires >= now {
                return;
            }
            self.order.pop_first();
            self.seen.remove(&key);
        }
    }

    pub(crate) fn insert(&mut self, nonce: &[u8], expires: i64, now: i64) -> Result<(), AuthFault> {
        self.purge(now);
        let key: [u8; 20] = Sha1::digest(nonce).into();
        if self.seen.contains_key(&key) || expires <= self.floor {
            return Err(AuthFault::Replay);
        }
        if self.seen.len() >= self.max
            && let Some((forgotten, old)) = self.order.pop_first()
        {
            self.seen.remove(&old);
            self.floor = self.floor.max(forgotten);
        }
        self.seen.insert(key, expires);
        self.order.insert((expires, key));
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
