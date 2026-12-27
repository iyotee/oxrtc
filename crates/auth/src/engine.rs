//! The engine of the internal method: users in a list, a request let through
//! when one of them fits it.
//!
//! A request is allowed when **some** user, in the order the list holds them
//! (explicit users, file users, the users the legacy keys stand for):
//!
//! 1. is reachable from the request's address (an empty `ips` is any address);
//! 2. holds a permission for the action, the stream and the protocol;
//! 3. is proven: `any` needs nothing (a wrong password does not matter, as in
//!    MediaMTX), a named user needs its password, its token, its Digest key,
//!    or a trusted proxy that names it.
//!
//! The permission is looked at before the password, so a user who could not
//! do the thing anyway costs no hashing; and a request that carries a
//! password but reached no hashing (an unknown name, a user without the
//! permission) is hashed against a dummy of the costliest kind configured, so
//! "no such user" and "wrong password" cost the same.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use futures_util::future::BoxFuture;
use oxrtc_core::auth::{
    Action, AuthRequest, Authorizer, Challenge, Credentials, Denied, DenyKind, Grant, Protocol, REALM, Scope,
};

use crate::credential::{Options, Secret};
use crate::digest;
use crate::user::{ANONYMOUS, Credential, User};
use crate::verify::{Verdict, Verifier, VerifierStats, costliest_dummy};

/// How long a client told "unavailable" is asked to wait.
const BUSY_RETRY: Duration = Duration::from_secs(2);

struct Snapshot {
    users: Vec<User>,
    /// The generation each user was last changed at, parallel to `users`.
    revisions: Vec<u64>,
    dummy: Option<Arc<Secret>>,
}

#[derive(Default)]
struct Seen {
    /// No credential came and one could make a user pass.
    could_ask: bool,
    /// The hashing gate ran for this request.
    verified: bool,
    /// The gate refused a permit.
    busy: bool,
}

/// What a request was let through by (the dry run and the log read it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// The user's configured name (`any` for everyone).
    pub user: String,
    /// Which of its permissions, from 0, roles first.
    pub permission: usize,
}

/// The verdict of [`Engine::explain`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Explanation {
    /// Let through by this rule.
    Allowed(Decision),
    /// Refused, and why, in words with no secret in them.
    Denied {
        /// What kind of refusal.
        kind: DenyKind,
        /// The credential was missing and one could make it pass.
        ask_credentials: bool,
    },
}

/// The internal method.
pub struct Engine {
    state: RwLock<Arc<Snapshot>>,
    verifier: Verifier,
    options: Options,
    generation: AtomicU64,
}

impl Engine {
    /// An engine over `users`, hashing behind `verifier`; `options` is what a
    /// dummy secret is made with.
    pub fn new(users: Vec<User>, verifier: Verifier, options: Options) -> Self {
        let engine =
            Self { state: RwLock::new(Arc::new(Snapshot::empty())), verifier, options, generation: AtomicU64::new(1) };
        let revisions = vec![1; users.len()];
        engine.install(users, revisions);
        engine
    }

    /// An engine that denies everything: no user.
    pub fn denying() -> Self {
        Self::new(Vec::new(), Verifier::standard(), Options::default())
    }

    fn install(&self, users: Vec<User>, revisions: Vec<u64>) {
        let dummy =
            costliest_dummy(users.iter().filter_map(|user| user.secret().map(|secret| &**secret)), &self.options);
        let snapshot = Arc::new(Snapshot { users, revisions, dummy });
        if let Ok(mut state) = self.state.write() {
            *state = snapshot;
        }
    }

    fn snapshot(&self) -> Arc<Snapshot> {
        match self.state.read() {
            Ok(state) => Arc::clone(&state),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    /// Swaps the users in one step. A user whose name and fingerprint did not
    /// change keeps its generation, so its sessions go on; a changed or new
    /// user gets a new one, and the sessions of a removed or changed user are
    /// no longer [`Authorizer::is_current`].
    pub fn replace(&self, users: Vec<User>) {
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let old = self.snapshot();
        let mut taken = vec![false; old.users.len()];
        let revisions = users
            .iter()
            .map(|user| {
                let same = old.users.iter().enumerate().find(|(index, kept)| {
                    !taken.get(*index).copied().unwrap_or(true)
                        && kept.name() == user.name()
                        && kept.fingerprint() == user.fingerprint()
                });
                match same {
                    Some((index, _)) => {
                        if let Some(flag) = taken.get_mut(index) {
                            *flag = true;
                        }
                        old.revisions.get(index).copied().unwrap_or(generation)
                    }
                    None => generation,
                }
            })
            .collect();
        self.install(users, revisions);
    }

    /// The names of the users, in order (`any` for everyone).
    pub fn user_names(&self) -> Vec<String> {
        self.snapshot().users.iter().map(|user| user.name().to_owned()).collect()
    }

    /// What the hashing gate counted.
    pub fn stats(&self) -> VerifierStats {
        self.verifier.stats()
    }

    /// The same decision the listeners get, without a grant: the dry run
    /// behind `oxrtc auth check`.
    pub async fn explain(&self, request: &AuthRequest<'_>) -> Explanation {
        match self.decide(request, false).await {
            Ok((decision, _, _)) => Explanation::Allowed(decision),
            Err(denied) => Explanation::Denied { kind: denied.kind, ask_credentials: denied.ask_credentials },
        }
    }

    /// Checks `password` of `name` against `secret` behind the gate.
    async fn proves(&self, secret: &Arc<Secret>, name: &str, password: &str, seen: &mut Seen) -> bool {
        seen.verified = true;
        match self.verifier.verify(secret, name, password.as_bytes()).await {
            Verdict::Match => true,
            Verdict::NoMatch => false,
            Verdict::Busy => {
                seen.busy = true;
                false
            }
        }
    }

    async fn grant(&self, request: &AuthRequest<'_>, login: bool) -> Result<Grant, Denied> {
        let (_, index, revision) = self.decide(request, login).await?;
        let snapshot = self.snapshot();
        let user = snapshot.users.get(index).ok_or_else(|| Denied::credentials("the users changed"))?;
        let name = if user.is_any() { ANONYMOUS } else { user.name() };
        let scope: Arc<dyn Scope> = Arc::clone(user.rules()) as Arc<dyn Scope>;
        Ok(Grant::new(name, None, request.protocol, scope, revision))
    }

    async fn decide(&self, request: &AuthRequest<'_>, login: bool) -> Result<(Decision, usize, u64), Denied> {
        let snapshot = self.snapshot();
        let mut seen = Seen::default();
        for (index, user) in snapshot.users.iter().enumerate() {
            if !user.networks().allows(request.ip) {
                continue;
            }
            // A login names a principal, whatever it may do: no permission is
            // asked, and only a user with a secret of its own can be one.
            if login && !matches!(user.credential(), Credential::Password(_) | Credential::Token(_)) {
                continue;
            }
            let permission = if login {
                0
            } else {
                let Some(found) = user.rules().find(request.action, request.path, request.protocol) else { continue };
                found
            };
            let proven = match (user.credential(), &request.credentials) {
                (Credential::None, Credentials::ProxyUser(name)) => {
                    user.is_proxy_only() && request.peer_trusted_proxy && name == user.name()
                }
                (Credential::None, _) => user.is_any(),
                (Credential::Password(_) | Credential::Token(_), Credentials::None) => {
                    seen.could_ask = true;
                    false
                }
                (Credential::Password(secret), Credentials::Password { user: name, pass }) if name == user.name() => {
                    self.proves(secret, name, pass, &mut seen).await
                }
                // OBS and the players that only have a bearer field send `user:pass` there.
                (Credential::Password(secret), Credentials::Token(token)) => match token.split_once(':') {
                    Some((name, pass)) if name == user.name() => self.proves(secret, name, pass, &mut seen).await,
                    _ => false,
                },
                (Credential::Password(secret), Credentials::Digest(response)) if response.username == user.name() => {
                    digest::matches(secret, response)
                }
                (Credential::Token(secret), Credentials::Token(token)) => {
                    self.proves(secret, user.name(), token, &mut seen).await
                }
                _ => false,
            };
            if proven {
                let revision = snapshot.revisions.get(index).copied().unwrap_or_default();
                return Ok((Decision { user: user.name().to_owned(), permission }, index, revision));
            }
        }
        // No hashing happened for a request that carried a password: do it
        // against a dummy, so an unknown name costs what a wrong password does.
        if let (false, Some(dummy), Some(text)) = (seen.verified, &snapshot.dummy, bearer_text(&request.credentials)) {
            let _ = self.verifier.verify(dummy, "", text.as_bytes()).await;
        }
        if seen.busy {
            return Err(Denied::unavailable(BUSY_RETRY, "the hashing gate is busy"));
        }
        if request.credentials.is_none() {
            let mut denied =
                if seen.could_ask { Denied::ask("credentials required") } else { Denied::credentials("no user fits") };
            denied.pause = Duration::ZERO;
            return Err(denied);
        }
        Err(Denied::credentials("no user fits"))
    }
}

/// The text a dummy is checked with: the password, or the token.
fn bearer_text(credentials: &Credentials) -> Option<&str> {
    match credentials {
        Credentials::Password { pass, .. } => Some(pass),
        Credentials::Token(token) => Some(token),
        _ => None,
    }
}

impl Snapshot {
    fn empty() -> Self {
        Self { users: Vec::new(), revisions: Vec::new(), dummy: None }
    }
}

impl Authorizer for Engine {
    fn authorize<'a>(&'a self, request: &'a AuthRequest<'a>) -> BoxFuture<'a, Result<Grant, Denied>> {
        Box::pin(self.grant(request, false))
    }

    fn identify<'a>(&'a self, request: &'a AuthRequest<'a>) -> BoxFuture<'a, Result<Grant, Denied>> {
        Box::pin(self.grant(request, true))
    }

    fn challenge(&self, protocol: Protocol) -> Challenge {
        let snapshot = self.snapshot();
        let reachable = |user: &&User| user.rules().covers_protocol(protocol);
        let basic = snapshot.users.iter().filter(reachable).any(|u| matches!(u.credential(), Credential::Password(_)));
        let bearer = snapshot.users.iter().filter(reachable).any(|u| matches!(u.credential(), Credential::Token(_)));
        let digest_capable = matches!(protocol, Protocol::Rtsp | Protocol::Http)
            && snapshot
                .users
                .iter()
                .filter(reachable)
                .any(|u| matches!(u.credential(), Credential::Password(secret) if digest::can_answer(secret)));
        Challenge { basic, digest: digest_capable, bearer, realm: REALM }
    }

    fn is_current(&self, grant: &Grant) -> bool {
        let snapshot = self.snapshot();
        let anonymous = &*grant.user == ANONYMOUS;
        snapshot.users.iter().zip(&snapshot.revisions).any(|(user, revision)| {
            *revision == grant.generation() && if anonymous { user.is_any() } else { user.name() == &*grant.user }
        })
    }
}

/// Whether the engine's users let `action` through at all, for the start-up
/// check that something can do `api`.
pub fn any_user_can(users: &[User], action: Action) -> bool {
    users.iter().any(|user| Protocol::ALL.iter().any(|p| user.rules().find(action, "", *p).is_some()))
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
