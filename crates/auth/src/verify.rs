//! Checking a password against a [`Secret`], with the hashing work bounded.
//!
//! A plain, `sha256:` or `ha1:` secret is checked in the caller's task, in
//! constant time. Argon2 and bcrypt cost tens of milliseconds and, for Argon2,
//! megabytes: they run on the blocking pool behind a gate of
//! `min(cpus / 2, 4)` permits, and a caller that cannot get a permit in two
//! seconds is told [`Verdict::Busy`] (the engine turns it into "unavailable",
//! 503) rather than queued without end. A flood of wrong passwords therefore
//! takes at most that many cores and `permits x argon2_max_memory_kib` of
//! memory, and the permit is held by the blocking job, not by the caller: a
//! caller that goes away does not free it before the hash is done.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use argon2::password_hash::PasswordHash;
use argon2::{Argon2, PasswordVerifier};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

use crate::credential::{MAX_SECRET_BYTES, Secret};
use crate::hashing::{Ha1Algorithm, REALM};

/// How long a caller waits for a hashing permit.
pub const GATE_WAIT: Duration = Duration::from_secs(2);
/// The most permits the gate ever holds.
pub const MAX_PERMITS: usize = 4;

/// The answer of a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The password is the secret's.
    Match,
    /// It is not (or is longer than a password may be).
    NoMatch,
    /// No hashing permit within the wait: the engine answers "unavailable".
    Busy,
}

/// What the gate counted, for the engine's counters (`/metrics`, `GET /api/auth`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerifierStats {
    /// Checks of a secret with no work factor.
    pub cheap: u64,
    /// Hashing checks that ran (Argon2 or bcrypt), a dummy's included.
    pub hashed: u64,
    /// Hashing checks that had to wait for a permit.
    pub waited: u64,
    /// Hashing checks refused after the wait ([`Verdict::Busy`]).
    pub busy: u64,
}

#[derive(Default)]
struct Counters {
    cheap: AtomicU64,
    hashed: AtomicU64,
    waited: AtomicU64,
    busy: AtomicU64,
}

/// The gate. Cheap to clone: the permits and the counters are shared.
#[derive(Clone)]
pub struct Verifier {
    permits: Arc<Semaphore>,
    capacity: usize,
    wait: Duration,
    counters: Arc<Counters>,
}

impl Verifier {
    /// A gate of `permits` (at least 1) hashing checks at once, each caller
    /// waiting `wait` at most.
    pub fn new(permits: usize, wait: Duration) -> Self {
        let capacity = permits.max(1);
        Self { permits: Arc::new(Semaphore::new(capacity)), capacity, wait, counters: Arc::default() }
    }

    /// `min(cpus / 2, 4)` permits (at least 1) and a [`GATE_WAIT`] wait.
    pub fn standard() -> Self {
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        Self::new((cpus / 2).clamp(1, MAX_PERMITS), GATE_WAIT)
    }

    /// The permits the gate was made with.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// The permits not held now.
    pub fn available(&self) -> usize {
        self.permits.available_permits()
    }

    /// The counters so far.
    pub fn stats(&self) -> VerifierStats {
        let c = &self.counters;
        VerifierStats {
            cheap: c.cheap.load(Ordering::Relaxed),
            hashed: c.hashed.load(Ordering::Relaxed),
            waited: c.waited.load(Ordering::Relaxed),
            busy: c.busy.load(Ordering::Relaxed),
        }
    }

    /// Checks `password` against `secret` of `user` (the user matters to a
    /// `ha1:` key only).
    pub async fn verify(&self, secret: &Arc<Secret>, user: &str, password: &[u8]) -> Verdict {
        if password.len() > MAX_SECRET_BYTES {
            return Verdict::NoMatch;
        }
        if !secret.is_slow() {
            self.counters.cheap.fetch_add(1, Ordering::Relaxed);
            return verdict(secret.matches(user, password));
        }
        let permit = match Arc::clone(&self.permits).try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => {
                self.counters.waited.fetch_add(1, Ordering::Relaxed);
                match tokio::time::timeout(self.wait, Arc::clone(&self.permits).acquire_owned()).await {
                    Ok(Ok(permit)) => permit,
                    _ => {
                        self.counters.busy.fetch_add(1, Ordering::Relaxed);
                        return Verdict::Busy;
                    }
                }
            }
        };
        self.counters.hashed.fetch_add(1, Ordering::Relaxed);
        let (secret, user, password) = (Arc::clone(secret), user.to_owned(), password.to_vec());
        let job = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            secret.matches(&user, &password)
        });
        match job.await {
            Ok(matched) => verdict(matched),
            Err(_) => Verdict::NoMatch,
        }
    }
}

fn verdict(matched: bool) -> Verdict {
    if matched { Verdict::Match } else { Verdict::NoMatch }
}

impl Secret {
    /// Whether `password` is this secret's, in constant time for the cheap
    /// kinds (both sides are hashed first, so the length does not show) and
    /// by the hash's own verifier for the others. **Blocks** for Argon2 and
    /// bcrypt: [`Verifier::verify`] is the way to call it from a task.
    pub fn matches(&self, user: &str, password: &[u8]) -> bool {
        match self {
            Self::Plain(expected) => bool::from(Sha256::digest(expected).ct_eq(&Sha256::digest(password))),
            Self::Sha256(expected) => bool::from(expected.as_slice().ct_eq(&Sha256::digest(password))),
            Self::Ha1 { algorithm, key } => bool::from(key.as_ref().ct_eq(&algorithm.key(user, REALM, password))),
            Self::Argon2 { phc, .. } => {
                PasswordHash::new(phc).is_ok_and(|hash| Argon2::default().verify_password(password, &hash).is_ok())
            }
            Self::Bcrypt { hash, .. } => bcrypt::verify(password, hash).unwrap_or(false),
        }
    }

    /// The Digest key of `user` at [`REALM`] for `algorithm`, when this secret
    /// can give it: a `ha1:` key of that algorithm, or a plain password (the
    /// key is made from it). A hash of the password cannot: Digest is
    /// refused for such a user.
    pub fn digest_key(&self, user: &str, algorithm: Ha1Algorithm) -> Option<Vec<u8>> {
        match self {
            Self::Plain(password) => Some(algorithm.key(user, REALM, password)),
            Self::Ha1 { algorithm: own, key } if *own == algorithm => Some(key.to_vec()),
            _ => None,
        }
    }
}

/// The dummy an unknown user is checked against: the costliest hashed secret
/// among `secrets`, made again with a password nobody knows. `None` when no
/// secret is slow, so there is nothing to equalize.
pub fn costliest_dummy<'a>(
    secrets: impl IntoIterator<Item = &'a Secret>,
    options: &crate::credential::Options,
) -> Option<Arc<Secret>> {
    let costliest = secrets.into_iter().filter(|s| s.is_slow()).max_by_key(|s| s.cost_estimate_us())?;
    crate::hashing::dummy_like(costliest, options).map(Arc::new)
}

#[cfg(test)]
#[path = "verify_tests.rs"]
mod tests;
