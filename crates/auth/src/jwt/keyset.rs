//! A verifier whose keys come from a JWKS that is fetched, kept and renewed
//! (F20X3): `jwt.jwks`, `jwt.jwks_file` and `jwt.issuer_discovery`.
//!
//! The rules, each one a test in `keyset_tests.rs`:
//!
//! - **first use**: nothing is fetched at start; the first token fetches. A
//!   fetch that fails is `Unavailable` (the caller answers 503, not 401: the
//!   token was not judged), and the next attempt waits 1 s, then 2, 4... up to
//!   60 s, so a down identity server is asked once in a while, not on every
//!   request;
//! - **periodic**: every `refresh` (3600 s, MediaMTX's constant) the first
//!   request that finds the set old fetches it; the others go on with the
//!   keys they have, they do not queue behind the fetch;
//! - **unknown kid**: a token the keys cannot verify (`kid` unknown, or the
//!   signature fails, which is what a rotation that reuses a name or a token
//!   without `kid` looks like) fetches the set at once, but at most every
//!   `refresh_min` (60 s): a rotation is followed in a second, not in an hour
//!   as MediaMTX does, and an attacker who invents kids costs one fetch a
//!   minute, not one per request;
//! - **stale**: a refresh that fails keeps the keys that work, up to
//!   `max_stale` (24 h) after the last success; then the set is dropped and
//!   the answer is `Unavailable` again. MediaMTX returns an error from the
//!   first request after the hour;
//! - **unchanged**: a body equal to the last one (or a 304 for the `ETag` sent)
//!   changes nothing, and the verified-token memory is kept; a different set
//!   replaces the keys and forgets that memory (a revoked key must not keep
//!   vouching);
//! - **file**: a `jwks_file` is looked at every 5 s by its length and
//!   modification time and read again only when they change; a token the keys
//!   do not know reads it again whatever those say (a rewrite of the same
//!   length within a coarse timestamp looks unchanged).
//!
//! Time is a parameter (`now`), as for [`super::Verifier`]; the network is the
//! [`HttpTransport`] the caller gives.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use super::claims::Identity;
use super::discovery::{self, MAX_CONFIGURATION_BYTES, Origin};
use super::jwks::{self, JwksError, MAX_DOCUMENT_BYTES};
use super::keyset_types::{BACKOFF_MAX, BACKOFF_START, DETAIL_BYTES, FORCED_MIN};
use super::{JwtError, Verifier};
use crate::transport::{HttpGet, HttpTransport};

pub use super::keyset_types::{
    FILE_MISS_MIN, FILE_POLL, KeySetConfig, KeySetConfigError, KeySetError, KeySetState, Source,
};

#[derive(Default)]
struct State {
    loaded: bool,
    fetched_at: Option<SystemTime>,
    last_attempt: Option<SystemTime>,
    next_refresh: Option<SystemTime>,
    retry_at: Option<SystemTime>,
    failures: u32,
    last_error: Option<String>,
    etag: Option<String>,
    digest: Option<[u8; 32]>,
    jwks_uri: Option<String>,
    stamp: Option<(SystemTime, u64)>,
    kids: Vec<String>,
    keys: usize,
    skipped: usize,
    attempts: u64,
}

/// Verifies tokens with keys it fetches.
pub struct KeySet {
    config: KeySetConfig,
    transport: Arc<dyn HttpTransport>,
    verifier: Verifier,
    state: Mutex<State>,
    gate: tokio::sync::Mutex<()>,
}

/// What an attempt found.
enum Fetched {
    /// A document to read.
    Document(Vec<u8>, Option<String>, Option<(SystemTime, u64)>),
    /// The copy held is current.
    NotModified,
}

impl KeySet {
    /// A key set over `verifier` (which starts with no keys: pass it built from
    /// `Verifier::new(config, vec![])`).
    pub fn new(
        config: KeySetConfig,
        transport: Arc<dyn HttpTransport>,
        verifier: Verifier,
    ) -> Result<Self, KeySetConfigError> {
        match &config.source {
            Source::Url(url) | Source::Discovery(url) => {
                Origin::of(url).map_err(|_| KeySetConfigError::BadUrl)?;
            }
            Source::File(_) => {}
        }
        if config.pin.is_some() && !config.is_https() {
            return Err(KeySetConfigError::PinWithoutTls);
        }
        let ordered = config.refresh_min <= config.refresh && config.refresh <= config.max_stale;
        if config.refresh_min.is_zero() || !ordered || config.timeout.is_zero() {
            return Err(KeySetConfigError::Periods);
        }
        Ok(Self { config, transport, verifier, state: Mutex::new(State::default()), gate: tokio::sync::Mutex::new(()) })
    }

    /// The verifier, for its counters.
    pub fn verifier(&self) -> &Verifier {
        &self.verifier
    }

    /// Checks `token` at `now`, fetching the keys when they are missing, old
    /// or do not know the token.
    pub async fn verify(&self, token: &str, now: SystemTime) -> Result<Arc<Identity>, KeySetError> {
        self.ensure(now).await?;
        let first = self.verifier.verify(token, now);
        if matches!(first, Err(JwtError::UnknownKey | JwtError::Signature)) && self.refresh_for_miss(now).await {
            return Ok(self.verifier.verify(token, now)?);
        }
        Ok(first?)
    }

    /// Fetches the keys now (`POST /api/auth/jwks/refresh`), whatever the
    /// schedule says, at most once a second. Returns how many keys are in use.
    pub async fn refresh_now(&self, now: SystemTime) -> Result<usize, KeySetError> {
        let _gate = self.gate.lock().await;
        let recent = self.lock().last_attempt.is_some_and(|at| now.duration_since(at).is_ok_and(|d| d < FORCED_MIN));
        if !recent {
            self.attempt(now, true).await;
        }
        let state = self.lock();
        match (&state.last_error, state.loaded) {
            (Some(detail), _) if state.failures > 0 => Err(unavailable(&state, now, detail)),
            _ => Ok(state.keys),
        }
    }

    /// What is held, without key material.
    pub fn state(&self, now: SystemTime) -> KeySetState {
        let state = self.lock();
        let stale = state.loaded && state.next_refresh.is_some_and(|due| now >= due) && state.failures > 0;
        KeySetState {
            source: self.describe(),
            kids: state.kids.clone(),
            keys: state.keys,
            skipped: state.skipped,
            fetched_at: state.fetched_at,
            last_attempt: state.last_attempt,
            next_refresh: state.next_refresh,
            last_error: state.last_error.clone(),
            failures: state.failures,
            attempts: state.attempts,
            stale,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn describe(&self) -> String {
        match &self.config.source {
            Source::File(path) => path.display().to_string(),
            Source::Url(url) | Source::Discovery(url) => {
                let end = url.find(['?', '#']).unwrap_or(url.len());
                url.get(..end).unwrap_or_default().to_owned()
            }
        }
    }

    /// Makes sure keys are held (first use) and renews them when due.
    async fn ensure(&self, now: SystemTime) -> Result<(), KeySetError> {
        enum Plan {
            Held,
            First,
            Periodic,
        }
        let plan = {
            let mut state = self.lock();
            self.expire(&mut state, now);
            if !state.loaded {
                if let Some(at) = state.retry_at.filter(|at| *at > now) {
                    let detail = state.last_error.clone().unwrap_or_default();
                    return Err(KeySetError::Unavailable {
                        retry_after: at.duration_since(now).unwrap_or_default(),
                        detail,
                    });
                }
                Plan::First
            } else if state.next_refresh.is_some_and(|due| now >= due) && state.retry_at.is_none_or(|at| now >= at) {
                Plan::Periodic
            } else {
                Plan::Held
            }
        };
        match plan {
            Plan::Held => Ok(()),
            Plan::First => {
                let _gate = self.gate.lock().await;
                let (loaded, wait) = {
                    let state = self.lock();
                    (state.loaded, state.retry_at.filter(|at| *at > now))
                };
                if !loaded && wait.is_none() {
                    self.attempt(now, false).await;
                }
                let state = self.lock();
                if state.loaded {
                    return Ok(());
                }
                Err(unavailable(&state, now, state.last_error.as_deref().unwrap_or_default()))
            }
            Plan::Periodic => {
                // one request renews the keys; the others go on with the ones they have
                if let Ok(_gate) = self.gate.try_lock() {
                    let due = {
                        let state = self.lock();
                        state.next_refresh.is_some_and(|due| now >= due) && state.retry_at.is_none_or(|at| now >= at)
                    };
                    if due {
                        self.attempt(now, false).await;
                    }
                }
                let state = self.lock();
                if state.loaded {
                    return Ok(());
                }
                // the keys were kept for as long as they may be and a renewal just failed
                Err(unavailable(&state, now, state.last_error.as_deref().unwrap_or_default()))
            }
        }
    }

    /// A token the keys could not verify: fetches the set again if the minimum
    /// time since the last attempt has passed. True when the keys may have
    /// changed and the token is worth verifying once more.
    async fn refresh_for_miss(&self, now: SystemTime) -> bool {
        let (_, minimum) = self.config.periods();
        let seen = {
            let state = self.lock();
            let spaced = state.last_attempt.is_none_or(|at| now.duration_since(at).is_ok_and(|d| d >= minimum));
            if !spaced || state.retry_at.is_some_and(|at| at > now) {
                return false;
            }
            state.attempts
        };
        let _gate = self.gate.lock().await;
        if self.lock().attempts != seen {
            // another request fetched while this one waited
            return true;
        }
        let before = self.lock().digest;
        self.attempt(now, true).await;
        let state = self.lock();
        state.last_error.is_none() && state.digest != before
    }

    /// Drops keys that a failing source has kept for longer than `max_stale`.
    fn expire(&self, state: &mut State, now: SystemTime) {
        let overdue =
            state.fetched_at.is_some_and(|at| now.duration_since(at).is_ok_and(|age| age > self.config.max_stale));
        if state.loaded && overdue && state.failures > 0 {
            let _ = self.verifier.set_keys(Vec::new());
            state.loaded = false;
            state.digest = None;
            state.etag = None;
            state.stamp = None;
            state.kids.clear();
            state.keys = 0;
        }
    }

    /// One fetch and its bookkeeping. The caller holds the gate. `recheck`
    /// (a token the keys do not know, a forced refresh) reads a file again
    /// whatever its length and time say: a rewrite of the same length within
    /// the file system's timestamp resolution looks unchanged to them.
    async fn attempt(&self, now: SystemTime, recheck: bool) {
        let (etag, stamp, held) = {
            let mut state = self.lock();
            state.attempts += 1;
            state.last_attempt = Some(now);
            (state.etag.clone(), state.stamp, state.loaded)
        };
        let outcome = match self.fetch(etag.filter(|_| held), stamp.filter(|_| held && !recheck)).await {
            Ok(Fetched::NotModified) => Ok(None),
            Ok(Fetched::Document(body, etag, stamp)) => self.apply(&body, etag, stamp).map(Some),
            Err(detail) => Err(detail),
        };
        let mut state = self.lock();
        let (refresh, _) = self.config.periods();
        match outcome {
            Ok(applied) => {
                if let Some(applied) = applied {
                    state.digest = Some(applied.digest);
                    state.etag = applied.etag;
                    state.stamp = applied.stamp;
                    state.kids = applied.kids;
                    state.keys = applied.keys;
                    state.skipped = applied.skipped;
                    state.loaded = true;
                }
                state.fetched_at = Some(now);
                state.next_refresh = Some(now.checked_add(refresh).unwrap_or(now));
                state.retry_at = None;
                state.failures = 0;
                state.last_error = None;
            }
            Err(detail) => {
                state.failures = state.failures.saturating_add(1);
                let wait = BACKOFF_START
                    .saturating_mul(1u32.checked_shl(state.failures.saturating_sub(1)).unwrap_or(u32::MAX))
                    .min(BACKOFF_MAX);
                state.retry_at = Some(now.checked_add(wait).unwrap_or(now));
                state.last_error = Some(detail);
                // a discovered address that stops answering is discovered again
                state.jwks_uri = None;
                if !state.loaded {
                    state.next_refresh = None;
                }
                self.expire(&mut state, now);
            }
        }
    }

    /// Gets the document; every failure is a sentence that quotes nothing.
    async fn fetch(&self, etag: Option<String>, stamp: Option<(SystemTime, u64)>) -> Result<Fetched, String> {
        let url = match &self.config.source {
            Source::File(path) => return read_file(path.clone(), stamp).await,
            Source::Url(url) => url.clone(),
            Source::Discovery(issuer) => self.discovered(issuer).await?,
        };
        let request = HttpGet {
            url,
            timeout: self.config.timeout,
            max_body: MAX_DOCUMENT_BYTES,
            pin: self.config.pin,
            if_none_match: etag,
        };
        let reply = self.transport.get(&request).await.map_err(|error| format!("the JWKS server: {error}"))?;
        match reply.status {
            200..=299 => Ok(Fetched::Document(reply.body, reply.etag, None)),
            304 => Ok(Fetched::NotModified),
            status => Err(format!("the JWKS server answered {status}")),
        }
    }

    async fn discovered(&self, issuer: &str) -> Result<String, String> {
        if let Some(known) = self.lock().jwks_uri.clone() {
            return Ok(known);
        }
        let url = discovery::well_known(issuer).map_err(|error| error.to_string())?;
        let request = HttpGet {
            url,
            timeout: self.config.timeout,
            max_body: MAX_CONFIGURATION_BYTES,
            pin: self.config.pin,
            if_none_match: None,
        };
        let reply = self.transport.get(&request).await.map_err(|error| format!("the discovery request: {error}"))?;
        if !(200..=299).contains(&reply.status) {
            return Err(format!("the discovery request was answered {}", reply.status));
        }
        let uri = discovery::jwks_uri(&reply.body, issuer).map_err(|error| error.to_string())?;
        self.lock().jwks_uri = Some(uri.clone());
        Ok(uri)
    }

    /// Reads the document and installs its keys, unless it is the one in use.
    fn apply(&self, body: &[u8], etag: Option<String>, stamp: Option<(SystemTime, u64)>) -> Result<Applied, String> {
        let parsed = jwks::parse(body, self.config.secret_allowed()).map_err(|error: JwksError| error.to_string())?;
        let skipped = parsed.skipped.len();
        let usable: Vec<_> = parsed.keys.into_iter().filter(|key| self.verifier.usable(key)).collect();
        if usable.is_empty() {
            return Err("no key in the JWKS is of a kind jwt.algorithms uses".to_owned());
        }
        let digest: [u8; 32] = Sha256::digest(body).into();
        let kids = usable.iter().filter_map(|key| key.kid().map(str::to_owned)).collect();
        let keys = usable.len();
        if self.lock().digest != Some(digest) {
            self.verifier.set_keys(usable).map_err(|error| error.to_string())?;
        }
        Ok(Applied { digest, etag, stamp, kids, keys, skipped })
    }
}

struct Applied {
    digest: [u8; 32],
    etag: Option<String>,
    stamp: Option<(SystemTime, u64)>,
    kids: Vec<String>,
    keys: usize,
    skipped: usize,
}

fn unavailable(state: &State, now: SystemTime, detail: &str) -> KeySetError {
    let retry_after = state.retry_at.and_then(|at| at.duration_since(now).ok()).unwrap_or(BACKOFF_START);
    let mut detail = detail.to_owned();
    detail.truncate(DETAIL_BYTES);
    KeySetError::Unavailable { retry_after, detail }
}

/// Reads a local JWKS, or reports that it did not change (same length and
/// modification time as the copy in use).
async fn read_file(path: PathBuf, held: Option<(SystemTime, u64)>) -> Result<Fetched, String> {
    let work = move || -> Result<Fetched, String> {
        use std::io::Read as _;
        let meta = std::fs::metadata(&path).map_err(|_| "the JWKS file cannot be read".to_owned())?;
        let stamp = (meta.modified().unwrap_or(UNIX_EPOCH), meta.len());
        if held == Some(stamp) {
            return Ok(Fetched::NotModified);
        }
        if meta.len() > MAX_DOCUMENT_BYTES as u64 {
            return Err(JwksError::TooLarge.to_string());
        }
        let mut body = Vec::new();
        std::fs::File::open(&path)
            .and_then(|file| file.take(MAX_DOCUMENT_BYTES as u64 + 1).read_to_end(&mut body))
            .map_err(|_| "the JWKS file cannot be read".to_owned())?;
        Ok(Fetched::Document(body, None, Some(stamp)))
    };
    tokio::task::spawn_blocking(work).await.map_err(|_| "the JWKS file cannot be read".to_owned())?
}

#[cfg(test)]
#[path = "keyset_tests.rs"]
mod tests;
