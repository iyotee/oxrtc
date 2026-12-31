//! The answer: a [`Grant`] or a [`Denied`], and the [`Authorizer`] that gives
//! them.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures_util::future::{self, BoxFuture};

use super::{Action, AuthRequest, Protocol};

/// The pause a refused credential waits before its refusal is sent (D24: a
/// guesser cannot hammer a listener, an honest typo costs a quarter second).
pub const REFUSAL_PAUSE: Duration = Duration::from_millis(250);

/// The longest single sleep of [`Grant::expired`]: a grant that ends later
/// than this sleeps again, so no timer is asked for an unbounded delay.
const LONGEST_SLEEP: Duration = Duration::from_secs(24 * 3600);

/// What a grant allows, held by the engine that gave it.
pub trait Scope: Send + Sync {
    /// Whether `action` on `path` through `protocol` is allowed.
    fn allows(&self, action: Action, path: &str, protocol: Protocol) -> bool;
    /// The actions with at least one rule, for `whoami` and the web interface.
    fn actions(&self) -> Vec<Action>;
    /// Whether `action` through `protocol` is allowed on every stream there
    /// is or will be, for a request that names none. `false` when unsure.
    fn everywhere(&self, _action: Action, _protocol: Protocol) -> bool {
        false
    }
}

/// What an authorized client may do, and until when.
#[derive(Clone)]
pub struct Grant {
    /// The user the client is: its configured name, a token's subject, the
    /// proxy-asserted name or `anonymous`.
    pub user: Arc<str>,
    /// When the grant ends (a token's `exp`, a backend's `expireAt`).
    pub expires_at: Option<SystemTime>,
    protocol: Protocol,
    scope: Arc<dyn Scope>,
    generation: u64,
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grant")
            .field("user", &self.user)
            .field("expires_at", &self.expires_at)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Grant {
    /// A grant of `scope` to `user`, given for a request through `protocol`
    /// by the authorizer whose users were at `generation`.
    pub fn new(
        user: impl Into<Arc<str>>,
        expires_at: Option<SystemTime>,
        protocol: Protocol,
        scope: Arc<dyn Scope>,
        generation: u64,
    ) -> Self {
        Self { user: user.into(), expires_at, protocol, scope, generation }
    }

    /// Whether `action` on `path` is allowed, without asking the authorizer
    /// again: a listing filters its streams with this.
    pub fn allows(&self, action: Action, path: &str) -> bool {
        self.scope.allows(action, path, self.protocol)
    }

    /// [`Grant::allows`] for a request that arrives by `protocol` rather than
    /// the one the grant was given for: a web session opened at the login
    /// (HTTP) is asked about a stream read over HLS or WebRTC.
    pub fn allows_through(&self, action: Action, path: &str, protocol: Protocol) -> bool {
        self.scope.allows(action, path, protocol)
    }

    /// Whether `action` through `protocol` holds on every stream: what a
    /// request that names no stream needs. `allows(action, "")` is not that:
    /// an `except` list does not name `""`.
    pub fn everywhere(&self, action: Action, protocol: Protocol) -> bool {
        self.scope.everywhere(action, protocol)
    }

    /// The actions this grant has a rule for.
    pub fn actions(&self) -> Vec<Action> {
        self.scope.actions()
    }

    /// The protocol the grant was given for.
    pub fn protocol(&self) -> Protocol {
        self.protocol
    }

    /// The generation of the authorizer's users the grant was made from.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Resolves when the grant ends, never when it has no end. A streaming
    /// response selects on it.
    pub fn expired(&self) -> BoxFuture<'static, ()> {
        let Some(end) = self.expires_at else { return Box::pin(future::pending()) };
        // The wait is measured once, on the monotonic clock: a wall clock that
        // steps while the grant sleeps does not move its end. A grant that
        // ends past `LONGEST_SLEEP` sleeps in several rounds.
        Box::pin(async move {
            loop {
                let Ok(left) = end.duration_since(SystemTime::now()) else { return };
                if left.is_zero() {
                    return;
                }
                tokio::time::sleep(left.min(LONGEST_SLEEP)).await;
                if left <= LONGEST_SLEEP {
                    return;
                }
            }
        })
    }
}

/// Why a request was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DenyKind {
    /// The credential is wrong, or right and not allowed: indistinguishable on
    /// purpose, so a guesser learns nothing from the answer.
    Credentials,
    /// The client's address is banned after too many failures.
    Banned,
    /// A backend or a key set that decides could not be reached.
    Unavailable,
    /// A token, a link or a grant is past its end.
    Expired,
}

/// A refusal and what the listener does with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Denied {
    /// Why.
    pub kind: DenyKind,
    /// No credential was sent and one could make this pass: the protocol
    /// sends its challenge and does not count a failure.
    pub ask_credentials: bool,
    /// How long the protocol sleeps before it answers: [`REFUSAL_PAUSE`] for a
    /// refused credential, zero otherwise.
    pub pause: Duration,
    /// When the client may try again (`Banned`, `Unavailable`).
    pub retry_after: Option<Duration>,
    /// For the log only: already redacted, at most 256 bytes.
    pub detail: String,
}

/// The longest `detail`.
const DETAIL_BYTES: usize = 256;

impl Denied {
    fn new(kind: DenyKind, detail: &str) -> Self {
        let mut end = detail.len().min(DETAIL_BYTES);
        while !detail.is_char_boundary(end) {
            end -= 1;
        }
        Self {
            kind,
            ask_credentials: false,
            pause: Duration::ZERO,
            retry_after: None,
            detail: detail.get(..end).unwrap_or_default().to_owned(),
        }
    }

    /// A credential was sent and refused, for whatever reason.
    pub fn credentials(detail: &str) -> Self {
        Self { pause: REFUSAL_PAUSE, ..Self::new(DenyKind::Credentials, detail) }
    }

    /// Nothing was sent and something could pass: ask for it.
    pub fn ask(detail: &str) -> Self {
        Self { ask_credentials: true, ..Self::new(DenyKind::Credentials, detail) }
    }

    /// The address is banned for `retry_after`.
    pub fn banned(retry_after: Duration, detail: &str) -> Self {
        Self { retry_after: Some(retry_after), ..Self::new(DenyKind::Banned, detail) }
    }

    /// What decides could not be reached.
    pub fn unavailable(retry_after: Duration, detail: &str) -> Self {
        Self { retry_after: Some(retry_after), ..Self::new(DenyKind::Unavailable, detail) }
    }

    /// The credential, the link or the grant is past its end.
    pub fn expired(detail: &str) -> Self {
        Self { pause: REFUSAL_PAUSE, ..Self::new(DenyKind::Expired, detail) }
    }
}

impl fmt::Display for Denied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match self.kind {
            DenyKind::Credentials if self.ask_credentials => "credentials required",
            DenyKind::Credentials => "refused",
            DenyKind::Banned => "address banned",
            DenyKind::Unavailable => "authentication unavailable",
            DenyKind::Expired => "expired",
        };
        if self.detail.is_empty() { f.write_str(what) } else { write!(f, "{what}: {}", self.detail) }
    }
}

impl std::error::Error for Denied {}

/// What a 401 may offer on one protocol.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Challenge {
    /// Basic is offered.
    pub basic: bool,
    /// Digest is offered: only when a user can be checked by it.
    pub digest: bool,
    /// A bearer token is accepted.
    pub bearer: bool,
    /// The realm to name.
    pub realm: &'static str,
}

/// Decides what a client may do. The only place a decision is made: a
/// listener never compares a credential itself.
///
/// The caller waits [`Denied::pause`] before it answers a refusal, ends a
/// session at [`Grant::expires_at`], and asks [`Authorizer::is_current`] about
/// the grant of a long session every 5 s.
pub trait Authorizer: Send + Sync + 'static {
    /// The grant for `request`, or why not.
    fn authorize<'a>(&'a self, request: &'a AuthRequest<'a>) -> BoxFuture<'a, Result<Grant, Denied>>;

    /// The grant of whoever the credentials in `request` name, whatever that
    /// principal may do (`request.action` and `request.path` are not asked): a
    /// web login lets in any principal, a viewer of one stream included, and
    /// its session then carries what the principal may do. Only a proof of
    /// identity counts: a user that needs no credential (`any`) or a name a
    /// trusted proxy asserts is not a login. The default asks
    /// [`Authorizer::authorize`], which is right for an authorizer with
    /// nothing to tell principals apart by.
    fn identify<'a>(&'a self, request: &'a AuthRequest<'a>) -> BoxFuture<'a, Result<Grant, Denied>> {
        self.authorize(request)
    }

    /// What a 401 on `protocol` may offer.
    fn challenge(&self, protocol: Protocol) -> Challenge;

    /// Whether `grant` still holds: `false` once its user was removed or
    /// changed, or its address was banned.
    fn is_current(&self, grant: &Grant) -> bool {
        let _ = grant;
        true
    }
}

/// The user `AllowAll` grants.
const ANONYMOUS: &str = "anonymous";

struct Everything;

impl Scope for Everything {
    fn allows(&self, _: Action, _: &str, _: Protocol) -> bool {
        true
    }

    fn actions(&self) -> Vec<Action> {
        Action::ALL.to_vec()
    }

    fn everywhere(&self, _: Action, _: Protocol) -> bool {
        true
    }
}

/// Everyone is `anonymous` and may do everything: `api.allow_unauthenticated`
/// and the tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct AllowAll;

impl Authorizer for AllowAll {
    fn authorize<'a>(&'a self, request: &'a AuthRequest<'a>) -> BoxFuture<'a, Result<Grant, Denied>> {
        let grant = Grant::new(ANONYMOUS, None, request.protocol, Arc::new(Everything), 0);
        Box::pin(future::ready(Ok(grant)))
    }

    fn challenge(&self, _: Protocol) -> Challenge {
        Challenge { basic: false, digest: false, bearer: false, realm: crate::auth::REALM }
    }
}
