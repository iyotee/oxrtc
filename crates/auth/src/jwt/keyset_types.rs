//! What a [`super::keyset::KeySet`] is configured with and what it answers (F20X3, D216).

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use super::JwtError;
use crate::transport::Pin;

/// How often a `jwks_file` is looked at.
pub const FILE_POLL: Duration = Duration::from_secs(5);
/// The shortest wait before a changed `jwks_file` is looked at because of a
/// token the keys do not know.
pub const FILE_MISS_MIN: Duration = Duration::from_secs(1);
/// The first wait after a failed fetch; it doubles up to [`BACKOFF_MAX`].
pub const BACKOFF_START: Duration = Duration::from_secs(1);
/// The longest wait after failed fetches.
pub const BACKOFF_MAX: Duration = Duration::from_secs(60);
/// The shortest time between two forced refreshes (`POST /api/auth/jwks/refresh`).
pub const FORCED_MIN: Duration = Duration::from_secs(1);
/// The longest detail kept of an error.
pub(super) const DETAIL_BYTES: usize = 200;

/// Where the keys come from.
#[derive(Debug, Clone)]
pub enum Source {
    /// `jwt.jwks`: an `http` or `https` URL.
    Url(String),
    /// `jwt.jwks_file`.
    File(PathBuf),
    /// `jwt.issuer_discovery`: the issuer (`jwt.issuer`), whose discovery
    /// document names the JWKS.
    Discovery(String),
}

/// How a [`KeySet`] gets and keeps its keys.
#[derive(Debug, Clone)]
pub struct KeySetConfig {
    /// Where.
    pub source: Source,
    /// `jwt.jwks_fingerprint`, for an `https` source.
    pub pin: Option<Pin>,
    /// `jwt.refresh_s`: 3600 s.
    pub refresh: Duration,
    /// `jwt.refresh_min_s`: 60 s.
    pub refresh_min: Duration,
    /// `jwt.max_stale_s`: 86400 s.
    pub max_stale: Duration,
    /// The time one fetch may take (`auth.http.timeout_ms` has MediaMTX's
    /// read timeout, 10 s).
    pub timeout: Duration,
}

impl KeySetConfig {
    /// The defaults of the plan for `source`.
    pub fn new(source: Source) -> Self {
        Self {
            source,
            pin: None,
            refresh: Duration::from_secs(3600),
            refresh_min: Duration::from_secs(60),
            max_stale: Duration::from_secs(86_400),
            timeout: Duration::from_secs(10),
        }
    }

    /// Whether the source is an `https` URL: the only place a pin means something.
    pub(super) fn is_https(&self) -> bool {
        match &self.source {
            Source::File(_) => false,
            Source::Url(url) | Source::Discovery(url) => {
                url.get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
            }
        }
    }

    /// A shared secret is taken from a file, or from a pinned `https` server.
    pub(super) fn secret_allowed(&self) -> bool {
        matches!(self.source, Source::File(_)) || (self.pin.is_some() && self.is_https())
    }

    pub(super) fn periods(&self) -> (Duration, Duration) {
        match self.source {
            Source::File(_) => (FILE_POLL, FILE_MISS_MIN),
            _ => (self.refresh, self.refresh_min),
        }
    }
}

/// A configuration the key set cannot honour. Found at start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeySetConfigError {
    /// The URL (or the issuer) is not an `http` or `https` URL, or holds userinfo.
    #[error("the jwks or issuer URL is not an http or https URL with a host and no userinfo")]
    BadUrl,
    /// A refresh period of zero, or `refresh_min` above `refresh`, or `max_stale` below `refresh`.
    #[error(
        "refresh_s, refresh_min_s and max_stale_s must be positive, with refresh_min_s <= refresh_s <= max_stale_s"
    )]
    Periods,
    /// A pin beside a plain `http` source or a file.
    #[error("jwks_fingerprint needs an https source")]
    PinWithoutTls,
}

/// Why a token could not be judged or was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeySetError {
    /// The token is refused.
    #[error("{0}")]
    Token(#[from] JwtError),
    /// The keys are not available: the answer is 503 and the token was not
    /// judged.
    #[error("the signing keys are not available: {detail}")]
    Unavailable {
        /// When to ask again.
        retry_after: Duration,
        /// What failed, in fixed words.
        detail: String,
    },
}

/// What `GET /api/auth` shows of the key set: no key material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySetState {
    /// The source without its query or userinfo.
    pub source: String,
    /// The `kid` of each key in use (a key without one is not listed).
    pub kids: Vec<String>,
    /// How many keys are in use.
    pub keys: usize,
    /// How many keys of the document were not taken.
    pub skipped: usize,
    /// The last successful fetch.
    pub fetched_at: Option<SystemTime>,
    /// The last attempt, successful or not.
    pub last_attempt: Option<SystemTime>,
    /// When the next periodic fetch is due.
    pub next_refresh: Option<SystemTime>,
    /// The last error, in fixed words.
    pub last_error: Option<String>,
    /// Consecutive failures.
    pub failures: u32,
    /// Attempts so far.
    pub attempts: u64,
    /// Whether the keys in use are older than `refresh` (a refresh failed).
    pub stale: bool,
}
