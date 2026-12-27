//! The API's settings that a reload can change while the server serves
//! (F22RL3, D187).
//!
//! [`Settings`] is everything a request reads of the file's `api:` section
//! besides what was bound at start: the credential, the permissions, the
//! origin policy, the framing policy, the web interface switch and the
//! version `GET /api` reports. It lives in a [`Live`] cell. A request takes
//! ONE snapshot at its top ([`crate::ApiState::settings`]) and reads
//! everything from it, so a request sees one consistent configuration: a swap
//! between its credential check and its permission check is never half seen,
//! and nothing a request holds changes under it.
//!
//! [`SettingsHandle`] is what the binary's reload component gets: it applies
//! a candidate in one swap and, when the credential changed, ends every web
//! login session (a session granted by the old credential is not carried
//! over). A WebSocket or WHEP session that is already open keeps playing: it
//! was granted when it began and holds no credential to check again.

use std::sync::{Arc, PoisonError, RwLock};

use crate::auth::Auth;
use crate::config::{ApiConfig, ConfigError, Permissions, ReportedVersion};
use crate::origins::Framing;
use crate::session::Sessions;
use crate::ws::OriginPolicy;

/// A value replaced as a whole and read as a snapshot: the poison-tolerant
/// `Arc<RwLock<Arc<T>>>` the crate uses for state a reload moves.
#[derive(Debug)]
pub struct Live<T>(Arc<RwLock<Arc<T>>>);

impl<T> Clone for Live<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Live<T> {
    /// A cell holding `value`.
    pub fn new(value: T) -> Self {
        Self(Arc::new(RwLock::new(Arc::new(value))))
    }

    /// What the cell holds now: a snapshot a later swap does not change.
    #[must_use]
    pub fn snapshot(&self) -> Arc<T> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Replaces the value and gives the one it replaced.
    pub fn swap(&self, value: T) -> Arc<T> {
        std::mem::replace(&mut *self.0.write().unwrap_or_else(PoisonError::into_inner), Arc::new(value))
    }
}

impl<T: Clone> Live<T> {
    /// Changes a copy of the value and swaps it in, under the write lock so
    /// that two updates never lose one another.
    pub fn update(&self, change: impl FnOnce(&mut T)) {
        let mut held = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let mut next = (**held).clone();
        change(&mut next);
        *held = Arc::new(next);
    }
}

/// What a request reads of the `api:` section that a reload may change.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Who may call the API (`api.username`, `api.password`, `api.token`,
    /// `api.allow_unauthenticated`).
    pub(crate) auth: Arc<Auth>,
    /// The routes that change the server which answer (`api.allow_*`).
    pub(crate) permissions: Permissions,
    /// Which pages may open `/api/ws`, change the server and read the API
    /// (`api.origin`).
    pub(crate) ws_origin: OriginPolicy,
    /// Which sites may frame the web interface (`api.frame_ancestors`).
    pub(crate) framing: Framing,
    /// Whether the web interface's pages are served (`api.web_ui`).
    pub(crate) web_ui: bool,
    /// What `GET /api`'s `version` says (`api.reported_version`).
    pub(crate) reported: ReportedVersion,
}

impl Settings {
    /// The defaults around `auth`: what [`crate::ApiState::new`] starts with.
    pub(crate) fn with_auth(auth: Auth) -> Self {
        Self {
            auth: Arc::new(auth),
            permissions: Permissions::default(),
            ws_origin: OriginPolicy::default(),
            framing: Framing::default(),
            web_ui: true,
            reported: ReportedVersion::default(),
        }
    }

    /// The settings of a configuration's `api:` section. Fails as the start
    /// does when the section would leave the API with no credential and no
    /// `api.allow_unauthenticated`, or with half of a Basic pair: a reload
    /// whose candidate fails here changes nothing.
    pub fn from_config(api: &ApiConfig) -> Result<Self, ConfigError> {
        Ok(Self {
            auth: Arc::new(Auth::from_config(api)?),
            permissions: api.permissions,
            ws_origin: api.origin.clone(),
            framing: api.frame_ancestors.clone(),
            web_ui: api.web_ui,
            reported: api.reported_version,
        })
    }

    /// Whether these settings leave the API open to any caller.
    #[must_use]
    pub fn is_unauthenticated(&self) -> bool {
        *self.auth == Auth::Unauthenticated
    }
}

/// What applying settings changed, for the report and the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Swapped {
    /// The credential differs: the web login sessions were ended.
    pub credential: bool,
    /// The permissions differ.
    pub permissions: bool,
    /// The origin policy differs.
    pub origin: bool,
    /// The framing policy differs.
    pub framing: bool,
    /// The web interface switch differs.
    pub web_ui: bool,
    /// The reported version differs.
    pub reported_version: bool,
}

impl Swapped {
    /// Whether anything changed.
    #[must_use]
    pub fn any(self) -> bool {
        self.credential || self.permissions || self.origin || self.framing || self.web_ui || self.reported_version
    }
}

/// The reload component's hold on a running API's settings.
#[derive(Debug, Clone)]
pub struct SettingsHandle {
    live: Live<Settings>,
    sessions: Arc<Sessions>,
}

impl SettingsHandle {
    pub(crate) fn new(live: Live<Settings>, sessions: Arc<Sessions>) -> Self {
        Self { live, sessions }
    }

    /// The settings in force now.
    #[must_use]
    pub fn current(&self) -> Arc<Settings> {
        self.live.snapshot()
    }

    /// Makes `next` the settings of every request that starts from now on,
    /// at once and as a whole. A changed credential ends every web login
    /// session (the cookie then answers `401` at its next request); open
    /// WebSocket and WHEP sessions are left alone.
    pub fn apply(&self, next: Settings) -> Swapped {
        let old = self.live.swap(next);
        let now = self.live.snapshot();
        let swapped = Swapped {
            credential: old.auth != now.auth,
            permissions: old.permissions != now.permissions,
            origin: old.ws_origin != now.ws_origin,
            framing: old.framing != now.framing,
            web_ui: old.web_ui != now.web_ui,
            reported_version: old.reported != now.reported,
        };
        if swapped.credential {
            let ended = self.sessions.clear();
            if ended > 0 {
                tracing::info!(ended, "api: the credential changed: web sessions ended");
            }
        }
        swapped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(token: &str) -> ApiConfig {
        ApiConfig { token: Some(token.into()), ..ApiConfig::default() }
    }

    #[test]
    fn a_snapshot_does_not_move_when_the_cell_is() {
        let cell = Live::new(1);
        let before = cell.snapshot();
        assert_eq!(*cell.swap(2), 1);
        assert_eq!((*before, *cell.snapshot()), (1, 2));
        cell.update(|v| *v += 10);
        assert_eq!(*cell.snapshot(), 12);
    }

    #[test]
    fn a_poisoned_lock_is_still_read_and_written() {
        let cell = Live::new(1);
        let held = cell.clone();
        let _ = std::thread::spawn(move || {
            let _guard = held.0.write().unwrap_or_else(PoisonError::into_inner);
            panic!("poisons the lock");
        })
        .join();
        assert_eq!(*cell.snapshot(), 1);
        cell.swap(3);
        assert_eq!(*cell.snapshot(), 3);
    }

    #[test]
    fn a_section_without_a_credential_is_not_settings() {
        let error = Settings::from_config(&ApiConfig::default()).unwrap_err().to_string();
        assert!(error.contains("api.token") || error.contains("credential"), "{error}");
        let open = ApiConfig { allow_unauthenticated: true, ..ApiConfig::default() };
        assert!(Settings::from_config(&open).unwrap().is_unauthenticated());
        assert!(Settings::from_config(&api("t")).is_ok());
    }

    #[test]
    fn a_login_the_old_credential_let_in_does_not_open_a_session_after_the_swap() {
        let live = Live::new(Settings::from_config(&api("one")).unwrap());
        let sessions = Arc::new(Sessions::new(crate::LoginLimits::default()));
        let handle = SettingsHandle::new(live, sessions.clone());
        let now = std::time::Instant::now();
        // A login read the generation, then the old credential, and judged
        // the caller by it...
        let began = sessions.epoch();
        // ...while the reload swapped the credential and ended the sessions.
        assert!(handle.apply(Settings::from_config(&api("two")).unwrap()).credential);
        assert!(sessions.open_in(now, None, Some(began)).is_none(), "the login of the old credential is refused");
        assert!(sessions.open_in(now, None, Some(sessions.epoch())).is_some(), "a login of the new one opens");
        assert_eq!(sessions.len(now), 1);
    }

    #[test]
    fn applying_names_what_moved_and_ends_sessions_only_for_a_credential() {
        let live = Live::new(Settings::from_config(&api("one")).unwrap());
        let sessions = Arc::new(Sessions::new(crate::LoginLimits::default()));
        let handle = SettingsHandle::new(live, sessions.clone());
        let now = std::time::Instant::now();
        let cookie = sessions.open(now).unwrap();
        let same = handle.apply(Settings::from_config(&api("one")).unwrap());
        assert!(!same.any());
        assert!(sessions.touch(&cookie, now), "nothing changed: the session stays");
        let mut permissions = api("one");
        permissions.web_ui = false;
        let moved = handle.apply(Settings::from_config(&permissions).unwrap());
        assert_eq!(moved, Swapped { web_ui: true, ..Swapped::default() });
        assert!(sessions.touch(&cookie, now), "a change that is not the credential keeps the session");
        let moved = handle.apply(Settings::from_config(&api("two")).unwrap());
        assert!(moved.credential);
        assert!(!sessions.touch(&cookie, now), "the credential changed: the session ended");
    }
}
