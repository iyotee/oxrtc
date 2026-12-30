//! JSON Web Token verification (F20X2): the `jwt` method of `auth.method`.
//!
//! A token is checked in this order, and the first failure ends it:
//! size and shape ([`token`]), the algorithm against the allow-list, a key of
//! that algorithm's family under the token's `kid` ([`key`], [`alg`]), the
//! signature ([`verify`]), then the claims ([`claims`]). Nothing here opens a
//! socket or reads the clock: the caller passes `now`, so every expiry rule is
//! tested without sleeping, and the key set comes from the caller (a file now,
//! a fetched JWKS in F20X3).
//!
//! Where it is stricter than MediaMTX 1.21.3 (golang-jwt): `none` and any
//! algorithm outside the list, a key of another family than the algorithm's,
//! a repeated key in the header or the payload, `crit`, a claim of the wrong
//! type, a rule in the permissions claim with an unknown field, an RSA key
//! under 2048 bits, a shared secret under 32 bytes. `docs/DECISIONS.md` lists
//! each with what golang-jwt does.

pub mod alg;
pub mod claims;
mod der;
pub mod discovery;
pub mod json;
pub mod jwks;
pub mod key;
pub mod keyset;
mod keyset_types;
mod pem;
pub mod token;
mod verify;

#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
#[cfg(any(test, feature = "fuzzing"))]
pub mod mint;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

pub use alg::{Algorithm, Curve, DEFAULT_ALLOWED, Family};
pub use claims::{ClaimsError, Identity, Permission, Policy};
pub use key::{Key, KeyError};
pub use token::TokenError;

/// The most keys a verifier holds (a JWKS is bounded the same way).
pub const MAX_KEYS: usize = 64;
/// The most verified tokens remembered.
pub const MAX_CACHE_ENTRIES: usize = 4096;

/// How tokens are checked.
#[derive(Debug, Clone)]
pub struct Config {
    /// The algorithms a token may use. Never contains `none`: there is no such
    /// value.
    pub algorithms: Vec<Algorithm>,
    /// What the claims must satisfy.
    pub policy: Policy,
    /// How long a verified token is remembered (`auth.cache_ttl_s`); never
    /// past its `exp`. Zero turns the memory off.
    pub cache_ttl: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            algorithms: DEFAULT_ALLOWED.to_vec(),
            policy: Policy {
                issuer: None,
                audience: None,
                leeway: Duration::from_secs(30),
                require_exp: false,
                claim_keys: vec!["oxrtc_permissions".to_owned()],
            },
            cache_ttl: Duration::from_secs(60),
        }
    }
}

/// A configuration the verifier cannot honour. Found at start, never per
/// request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// `algorithms` is empty.
    #[error("jwt.algorithms is empty")]
    NoAlgorithms,
    /// `claim_key` is empty.
    #[error("jwt.claim_key names no claim")]
    NoClaimKey,
    /// More than [`MAX_KEYS`] keys.
    #[error("a verifier holds at most {MAX_KEYS} keys")]
    TooManyKeys,
    /// A key that no allowed algorithm can use: it would never verify a token.
    #[error("key {index} is {family:?} and none of jwt.algorithms uses that kind of key")]
    KeyWithoutAlgorithm {
        /// Position in the key list.
        index: usize,
        /// The key's family.
        family: Family,
    },
}

/// Why a token was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JwtError {
    /// The token is not a token, or its header is refused.
    #[error("{0}")]
    Token(#[from] TokenError),
    /// The header names an algorithm that does not exist or is not allowed.
    #[error("token signing method is invalid")]
    Algorithm,
    /// No key answers to the token's `kid` (or the verifier holds none): the
    /// case where F20X3 fetches the key set again.
    #[error("key not found: kid")]
    UnknownKey,
    /// The verifier holds keys, none of them of the algorithm's family.
    #[error("the key is not of the kind the token's algorithm needs")]
    KeyFamily,
    /// No candidate key verifies the signature.
    #[error("token signature is invalid")]
    Signature,
    /// The signature is good and the claims are refused.
    #[error("token has invalid claims: {0}")]
    Claims(#[from] ClaimsError),
}

/// Counters, for the tests and for the API's auth state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Signatures actually checked.
    pub signatures_checked: u64,
    /// Tokens answered from the memory of verified ones.
    pub cache_hits: u64,
}

struct Remembered {
    identity: Arc<Identity>,
    until: SystemTime,
}

/// Verifies tokens against a key set.
pub struct Verifier {
    config: Config,
    keys: RwLock<Arc<Vec<Key>>>,
    cache: Mutex<HashMap<[u8; 32], Remembered>>,
    /// Counts the key sets installed: a verdict reached under an older one is
    /// never remembered.
    generation: AtomicU64,
    checked: AtomicU64,
    hits: AtomicU64,
}

/// The keys one verification works with, and which key set they were.
struct Snapshot {
    generation: u64,
    keys: Arc<Vec<Key>>,
}

impl Verifier {
    /// A verifier for `config` holding `keys`.
    pub fn new(config: Config, keys: Vec<Key>) -> Result<Self, ConfigError> {
        if config.algorithms.is_empty() {
            return Err(ConfigError::NoAlgorithms);
        }
        if config.policy.claim_keys.iter().all(String::is_empty) {
            return Err(ConfigError::NoClaimKey);
        }
        check_keys(&config, &keys)?;
        Ok(Self {
            config,
            keys: RwLock::new(Arc::new(keys)),
            cache: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(0),
            checked: AtomicU64::new(0),
            hits: AtomicU64::new(0),
        })
    }

    /// Replaces the key set and forgets every verified token (a key that was
    /// revoked must not keep vouching for the tokens it signed).
    pub fn set_keys(&self, keys: Vec<Key>) -> Result<(), ConfigError> {
        check_keys(&self.config, &keys)?;
        *self.keys.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(keys);
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        // the count moves with the clear, under the lock `remember` takes: a
        // verification that started on the old keys cannot put its verdict back
        self.generation.fetch_add(1, Ordering::SeqCst);
        cache.clear();
        Ok(())
    }

    /// Whether some allowed algorithm can verify with `key`: a key set that
    /// arrives from a JWKS is filtered with this before [`Verifier::set_keys`],
    /// which refuses a key that could never verify anything.
    pub fn usable(&self, key: &Key) -> bool {
        self.config.algorithms.iter().any(|algorithm| algorithm.family() == key.family())
    }

    /// The counters.
    pub fn stats(&self) -> Stats {
        Stats {
            signatures_checked: self.checked.load(Ordering::Relaxed),
            cache_hits: self.hits.load(Ordering::Relaxed),
        }
    }

    /// Checks `token` at `now`. A token that verified is remembered by its
    /// hash until the sooner of its `exp` and `cache_ttl`, so a client that
    /// sends it on every request costs one signature check, not one per
    /// request.
    pub fn verify(&self, token: &str, now: SystemTime) -> Result<Arc<Identity>, JwtError> {
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        if let Some(found) = self.remembered(&digest, now) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(found);
        }
        self.verify_in(&self.snapshot(), token, digest, now)
    }

    /// The generation first, then the keys: a snapshot never pairs a new count
    /// with old keys, so a verdict it reaches is remembered only if no key set
    /// was installed since.
    fn snapshot(&self) -> Snapshot {
        let generation = self.generation.load(Ordering::SeqCst);
        Snapshot { generation, keys: Arc::clone(&self.keys.read().unwrap_or_else(PoisonError::into_inner)) }
    }

    fn verify_in(
        &self,
        snapshot: &Snapshot,
        token: &str,
        digest: [u8; 32],
        now: SystemTime,
    ) -> Result<Arc<Identity>, JwtError> {
        let parts = token::split(token)?;
        let algorithm = Algorithm::parse(&parts.header.alg)
            .filter(|algorithm| self.config.algorithms.contains(algorithm))
            .ok_or(JwtError::Algorithm)?;
        let keys = &snapshot.keys;
        if keys.is_empty() {
            return Err(JwtError::UnknownKey);
        }
        // the family first, so that no key of another kind is ever a candidate;
        // then the kid, so that a token naming a key nobody holds says so
        let of_family: Vec<&Key> = keys.iter().filter(|key| key.family() == algorithm.family()).collect();
        if of_family.is_empty() {
            return Err(JwtError::KeyFamily);
        }
        let usable: Vec<&Key> = of_family
            .into_iter()
            .filter(|key| match (&parts.header.kid, key.kid()) {
                (Some(wanted), Some(own)) => wanted == own,
                _ => true,
            })
            .collect();
        if usable.is_empty() {
            return Err(JwtError::UnknownKey);
        }
        self.checked.fetch_add(1, Ordering::Relaxed);
        let message = parts.signing_input.as_bytes();
        if !usable.iter().any(|key| verify::check(algorithm, key, message, &parts.signature)) {
            return Err(JwtError::Signature);
        }
        let identity = Arc::new(claims::read(&parts.payload, &self.config.policy, now)?);
        self.remember(digest, &identity, now, snapshot.generation);
        Ok(identity)
    }

    fn remembered(&self, digest: &[u8; 32], now: SystemTime) -> Option<Arc<Identity>> {
        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.get(digest).filter(|entry| now < entry.until).map(|entry| Arc::clone(&entry.identity))
    }

    fn remember(&self, digest: [u8; 32], identity: &Arc<Identity>, now: SystemTime, generation: u64) {
        let Some(horizon) = now.checked_add(self.config.cache_ttl).filter(|_| !self.config.cache_ttl.is_zero()) else {
            return;
        };
        let until = identity.expires_at.map_or(horizon, |exp| exp.min(horizon));
        if until <= now {
            return;
        }
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if self.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.retain(|_, entry| now < entry.until);
            if cache.len() >= MAX_CACHE_ENTRIES {
                cache.clear();
            }
        }
        cache.insert(digest, Remembered { identity: Arc::clone(identity), until });
    }
}

fn check_keys(config: &Config, keys: &[Key]) -> Result<(), ConfigError> {
    if keys.len() > MAX_KEYS {
        return Err(ConfigError::TooManyKeys);
    }
    for (index, key) in keys.iter().enumerate() {
        if !config.algorithms.iter().any(|algorithm| algorithm.family() == key.family()) {
            return Err(ConfigError::KeyWithoutAlgorithm { index, family: key.family() });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
