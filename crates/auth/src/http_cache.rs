//! The answers of the backend that may be reused (`cache_ttl_ms`,
//! `deny_cache_ttl_ms`; both off by default, so every request asks, as
//! MediaMTX does). Keyed by an HMAC of the whole question but the session id
//! under a key drawn at start: the cache holds no password, and two different
//! passwords never share an entry.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use aws_lc_rs::hmac;
use tokio::time::Instant;

/// The most answers held.
pub(crate) const MAX_ENTRIES: usize = 4096;

/// An answer that may be reused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Held {
    Allow { user: String, expires_at: Option<SystemTime> },
    Deny { detail: String, expired: bool },
}

pub(crate) struct Cache {
    key: hmac::Key,
    entries: Mutex<HashMap<[u8; 32], (Instant, Held)>>,
}

impl Cache {
    pub(crate) fn new() -> Self {
        let mut seed = [0u8; 32];
        // Without randomness the key is fixed: the entries still cannot be
        // read or forged by a client, who never sees a key or a tag.
        let _ = getrandom::fill(&mut seed);
        Self { key: hmac::Key::new(hmac::HMAC_SHA256, &seed), entries: Mutex::new(HashMap::new()) }
    }

    pub(crate) fn tag(&self, question: &[u8]) -> [u8; 32] {
        let mut out = [0u8; 32];
        out.copy_from_slice(hmac::sign(&self.key, question).as_ref());
        out
    }

    pub(crate) fn get(&self, tag: &[u8; 32], now: SystemTime) -> Option<Held> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let (until, held) = entries.get(tag)?;
        let ended = matches!(held, Held::Allow { expires_at: Some(end), .. } if *end <= now);
        if *until <= Instant::now() || ended {
            entries.remove(tag);
            return None;
        }
        Some(held.clone())
    }

    /// Keeps `held` for `ttl` (nothing when zero). A full cache drops what has
    /// run out, then whatever comes first: an entry only saves a call.
    pub(crate) fn put(&self, tag: [u8; 32], held: Held, ttl: Duration) {
        if ttl.is_zero() {
            return;
        }
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.len() >= MAX_ENTRIES && !entries.contains_key(&tag) {
            entries.retain(|_, (until, _)| *until > now);
            if entries.len() >= MAX_ENTRIES
                && let Some(first) = entries.keys().next().copied()
            {
                entries.remove(&first);
            }
        }
        entries.insert(tag, (now + ttl, held));
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}
