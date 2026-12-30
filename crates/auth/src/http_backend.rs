//! The `http` method of `auth.method` (F20X4): every request is asked of a
//! backend with MediaMTX's payload, and its answer is the decision.
//!
//! What it does, in order: an excluded request is let through; a proof a
//! backend cannot check (Digest, a proxy's user) is refused without asking; a
//! request with no credential is asked (or, with `ask_without_credentials:
//! false`, told to send one); a cached answer is reused; a place among
//! `max_in_flight` is taken (64 may wait, the next is told "unavailable"); the
//! question is posted and the answer read by [`crate::http_reply`].
//!
//! The grant covers what was asked and nothing else, on the protocol it was
//! asked for: the backend said yes to one action on one stream, so a listener
//! asks again for another. It ends at the backend's `expireAt`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use futures_util::future::BoxFuture;
use oxrtc_core::auth::{
    Action, AuthRequest, Authorizer, Challenge, Credentials, Denied, Grant, Protocol, REALM, Scope,
};
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::{Instant, timeout};

use crate::http_cache::{Cache, Held};
use crate::http_config::HttpBackendConfig;
use crate::http_payload::{self, Payload};
use crate::http_reply::{self, MAX_REPLY_BYTES, Verdict};
use crate::transport::{HttpPost, HttpTransport, TransportError};
use crate::user::ANONYMOUS;

/// Requests that may wait for a place among `max_in_flight`.
pub const MAX_WAITING: usize = 64;
/// How long a client told "unavailable" is asked to wait.
const RETRY: Duration = Duration::from_secs(5);

/// The clock `expireAt` is read against.
pub type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// What the method counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BackendStats {
    /// Questions posted.
    pub calls: u64,
    /// Answers taken from the cache.
    pub cache_hits: u64,
    /// Requests that got no answer (5xx, network, a full queue).
    pub unavailable: u64,
}

/// The `http` method.
pub struct HttpBackend {
    config: HttpBackendConfig,
    transport: Arc<dyn HttpTransport>,
    clock: Clock,
    places: Semaphore,
    waiting: AtomicUsize,
    cache: Cache,
    calls: AtomicU64,
    hits: AtomicU64,
    unavailable: AtomicU64,
}

/// One place in the queue, given back however the wait ends (a client that
/// hangs up drops the future).
struct Waiting<'a>(&'a AtomicUsize);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What a yes covers: the action asked (and what `api` covers), on the stream
/// asked, over the protocol asked.
struct Asked {
    action: Action,
    path: String,
    protocol: Protocol,
}

impl Scope for Asked {
    fn allows(&self, action: Action, path: &str, protocol: Protocol) -> bool {
        let stream = !action.needs_path() || !self.action.needs_path() || path == self.path;
        self.action.covers(action) && stream && protocol == self.protocol
    }

    fn actions(&self) -> Vec<Action> {
        Action::ALL.into_iter().filter(|action| self.action.covers(*action)).collect()
    }

    // The backend answered for one question: only an action no stream names
    // is known to hold for every stream.
    fn everywhere(&self, action: Action, protocol: Protocol) -> bool {
        !self.action.needs_path() && self.action.covers(action) && protocol == self.protocol
    }
}

fn grant(request: &AuthRequest<'_>, user: &str, expires_at: Option<SystemTime>) -> Grant {
    let scope = Asked { action: request.action, path: request.path.to_owned(), protocol: request.protocol };
    let user = if user.is_empty() { ANONYMOUS } else { user };
    Grant::new(user, expires_at, request.protocol, Arc::new(scope), 1)
}

impl HttpBackend {
    /// A backend asked as `config` says, over `transport`.
    pub fn new(config: HttpBackendConfig, transport: Arc<dyn HttpTransport>) -> Self {
        Self::with_clock(config, transport, Arc::new(SystemTime::now))
    }

    /// The same with a clock of the caller's (tests).
    pub fn with_clock(config: HttpBackendConfig, transport: Arc<dyn HttpTransport>, clock: Clock) -> Self {
        let places = Semaphore::new(config.max_in_flight.max(1));
        Self {
            config,
            transport,
            clock,
            places,
            waiting: AtomicUsize::new(0),
            cache: Cache::new(),
            calls: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            unavailable: AtomicU64::new(0),
        }
    }

    /// The counters.
    pub fn stats(&self) -> BackendStats {
        BackendStats {
            calls: self.calls.load(Ordering::Relaxed),
            cache_hits: self.hits.load(Ordering::Relaxed),
            unavailable: self.unavailable.load(Ordering::Relaxed),
        }
    }

    fn down(&self, detail: &str) -> Denied {
        self.unavailable.fetch_add(1, Ordering::Relaxed);
        Denied::unavailable(RETRY, detail)
    }

    async fn place(&self, deadline: Instant) -> Result<SemaphorePermit<'_>, Denied> {
        if let Ok(permit) = self.places.try_acquire() {
            return Ok(permit);
        }
        let ahead = self.waiting.fetch_add(1, Ordering::AcqRel);
        let _waiting = Waiting(&self.waiting);
        if ahead >= MAX_WAITING {
            return Err(self.down("too many questions wait for the backend"));
        }
        match tokio::time::timeout_at(deadline, self.places.acquire()).await {
            Ok(Ok(permit)) => Ok(permit),
            _ => Err(self.down("no place for a question to the backend in time")),
        }
    }

    async fn decide(&self, request: &AuthRequest<'_>) -> Result<Grant, Denied> {
        let named = match &request.credentials {
            Credentials::Password { user, .. } => user.as_str(),
            _ => "",
        };
        if self.config.exclude.find(request.action, request.path, request.protocol).is_some() {
            return Ok(grant(request, named, None));
        }
        let payload =
            http_payload::of(request, self.config.extended).map_err(|unsendable| Denied::credentials(unsendable.0))?;
        let nothing = payload.user.is_empty() && payload.password.is_empty() && payload.token.is_empty();
        if nothing && !self.config.ask_without_credentials {
            return Err(Denied::ask("credentials required"));
        }
        let failed = |_| Denied::credentials("the question could not be written");
        // The session id differs for every connection: it is not part of what
        // an answer is about.
        let tag = self.cache.tag(&serde_json::to_vec(&Payload { id: None, ..payload.clone() }).map_err(failed)?);
        if let Some(held) = self.cache.get(&tag, (self.clock)()) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return match held {
                Held::Allow { user, expires_at } => Ok(grant(request, &user, expires_at)),
                Held::Deny { detail, expired } => Err(refusal(nothing, expired, &detail)),
            };
        }
        let deadline = Instant::now() + self.config.timeout;
        let _place = self.place(deadline).await?;
        let post = HttpPost {
            url: self.config.url.clone(),
            timeout: deadline.saturating_duration_since(Instant::now()),
            max_body: MAX_REPLY_BYTES,
            pin: self.config.pin,
            headers: self.config.headers.clone(),
            body: serde_json::to_vec(&payload).map_err(failed)?,
        };
        self.calls.fetch_add(1, Ordering::Relaxed);
        // The transport keeps the timeout; this one holds if it does not.
        let answer = timeout(post.timeout, self.transport.post_json(&post)).await;
        let reply = match answer.unwrap_or(Err(TransportError::Timeout)) {
            Ok(reply) => reply,
            Err(TransportError::TooLarge) => {
                return Err(refusal(nothing, false, "the backend's answer is longer than 128 KiB"));
            }
            Err(error) => return Err(self.down(&format!("the backend: {error}"))),
        };
        match http_reply::read(reply.status, &reply.body, (self.clock)()) {
            Verdict::Allow { expires_at, user } => {
                let user = user.unwrap_or_else(|| payload.user.clone());
                let left = expires_at.and_then(|end| end.duration_since((self.clock)()).ok());
                let ttl = left.map_or(self.config.cache_ttl, |left| left.min(self.config.cache_ttl));
                self.cache.put(tag, Held::Allow { user: user.clone(), expires_at }, ttl);
                Ok(grant(request, &user, expires_at))
            }
            Verdict::Unavailable => Err(self.down(&format!("the backend answered {}", reply.status))),
            Verdict::Expired => Err(self.refuse(tag, nothing, true, "the backend's expireAt is past".to_owned())),
            Verdict::Deny(why) => {
                let detail = if why == "status" {
                    let quoted = http_reply::excerpt(&reply.body, self.secrets(&payload).iter().map(String::as_str));
                    format!("the backend answered {} {quoted}", reply.status)
                } else {
                    format!("the backend's answer: {why}")
                };
                Err(self.refuse(tag, nothing, false, detail))
            }
        }
    }

    fn refuse(&self, tag: [u8; 32], nothing: bool, expired: bool, detail: String) -> Denied {
        let denied = refusal(nothing, expired, &detail);
        self.cache.put(tag, Held::Deny { detail, expired }, self.config.deny_cache_ttl);
        denied
    }

    /// Every text of a question that a log line must not repeat.
    fn secrets(&self, payload: &Payload<'_>) -> Vec<String> {
        let mut secrets = vec![payload.password.clone(), payload.token.clone(), payload.query.to_owned()];
        secrets.extend(self.config.headers.iter().map(|(_, value)| value.clone()));
        secrets.extend(self.config.headers.iter().filter_map(|(_, v)| v.split_once(' ')).map(|(_, v)| v.to_owned()));
        let pairs = http_payload::query_pairs(payload.query).unwrap_or_default();
        let secret = ["user", "pass", "password", "token", "jwt", "key"];
        secrets.extend(pairs.into_iter().filter(|(key, _)| secret.contains(&key.as_str())).map(|(_, value)| value));
        secrets
    }
}

/// A no: a request that carried nothing is asked for a credential (MediaMTX's
/// `AskCredentials`), the others are refused.
fn refusal(nothing: bool, expired: bool, detail: &str) -> Denied {
    if nothing {
        Denied::ask(detail)
    } else if expired {
        Denied::expired(detail)
    } else {
        Denied::credentials(detail)
    }
}

impl Authorizer for HttpBackend {
    fn authorize<'a>(&'a self, request: &'a AuthRequest<'a>) -> BoxFuture<'a, Result<Grant, Denied>> {
        Box::pin(self.decide(request))
    }

    /// Basic and Bearer: a backend cannot check a Digest response.
    fn challenge(&self, _: Protocol) -> Challenge {
        Challenge { basic: true, digest: false, bearer: true, realm: REALM }
    }
}

#[cfg(test)]
#[path = "http_backend_tests.rs"]
mod tests;
