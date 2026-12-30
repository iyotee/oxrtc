//! From the file to the users the engine holds: the `auth:` section, the
//! legacy keys, the start-up refusals.
//!
//! Every refusal names the key and none is relaxed by default:
//!
//! - an anonymous user (`any`, no `ips`) holding anything but `read` and
//!   `playback` (publish, api, streams, config, talk, record, metrics, pprof)
//!   unless `auth.allow_anonymous: true` (MediaMTX's default hands `api`,
//!   `metrics` and `pprof` to `any` on localhost: oxrtc's version is `ips`
//!   written out, and `api` is still refused when the API listens beyond
//!   loopback);
//! - a name used twice by named users, or by a named user and a legacy key;
//! - no user able to do `api` when `api.allow_unauthenticated` is not set
//!   (SEC-001, D7), when the internal method is the only one;
//! - the refusals of the pieces: a hash above the memory bound, a regular
//!   expression that does not compile, an unknown role, a path on an action
//!   that names no stream.

use std::path::PathBuf;

use oxrtc_core::auth::Action;
use serde_norway::Value;

use crate::config::{AuthSection, ConfigError, Method};
use crate::credential::{Options, SecretKind};
use crate::legacy;
use crate::pattern::RegexBudget;
use crate::user::{Origin, User};

/// What the rest of the configuration says that the refusals need.
#[derive(Debug, Clone, Default)]
pub struct Environment {
    /// `api.allow_unauthenticated`.
    pub api_allow_unauthenticated: bool,
    /// The API listens on an address that is not loopback.
    pub api_beyond_loopback: bool,
    /// What a relative `file:` path is relative to.
    pub base_dir: Option<PathBuf>,
}

impl Environment {
    /// What the rest of the file says: `api.allow_unauthenticated`, and
    /// whether `api.listen` names an address that is not loopback (`:1984`
    /// and `0.0.0.0:1984` do; a missing key says nothing: the default is the
    /// API listener's to state).
    pub fn from_root(root: &Value, base_dir: Option<PathBuf>) -> Self {
        let api = mapping_of(root, "api");
        let allow =
            api.and_then(|api| mapping_of(api, "allow_unauthenticated")).and_then(Value::as_bool).unwrap_or(false);
        let listen = api.and_then(|api| mapping_of(api, "listen")).and_then(Value::as_str);
        let beyond = listen.is_some_and(|listen| {
            let host = listen.rsplit_once(':').map_or(listen, |(host, _)| host).trim_matches(['[', ']']);
            !(host == "localhost" || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback()))
        });
        Self { api_allow_unauthenticated: allow, api_beyond_loopback: beyond, base_dir }
    }
}

/// The users, and what the operator should be told at start.
#[derive(Debug)]
pub struct Built {
    /// Explicit users first, then the legacy keys' users.
    pub users: Vec<User>,
    /// Lines for the start-up log.
    pub warnings: Vec<String>,
}

/// The actions an anonymous user may hold without `allow_anonymous`.
const OPEN_ACTIONS: [Action; 2] = [Action::Read, Action::Playback];

fn refused(key: String, problem: impl Into<String>) -> ConfigError {
    ConfigError { key, problem: problem.into() }
}

impl AuthSection {
    /// Builds every user and applies the refusals. `legacy` are the users
    /// the legacy keys stand for ([`legacy_users`]).
    pub fn build(&self, legacy: Vec<User>, env: &Environment) -> Result<Built, ConfigError> {
        let options = Options {
            argon2_max_memory_kib: self.argon2_max_memory_kib,
            base_dir: env.base_dir.clone(),
            ..Options::default()
        };
        let mut budget = RegexBudget::new();
        let mut users = Vec::with_capacity(self.users.len() + legacy.len());
        for (index, spec) in self.users.iter().enumerate() {
            let user = spec
                .build(&self.roles, &options, &mut budget, Origin::Config)
                .map_err(|error| refused(format!("auth.users[{index}]"), error.to_string()))?;
            users.push(user);
        }
        users.extend(legacy);
        self.check_names(&users)?;
        self.check_anonymous(&users, env)?;
        if self.methods == [Method::Internal]
            && !env.api_allow_unauthenticated
            && !crate::engine::any_user_can(&users, Action::Api)
        {
            return Err(refused(
                "auth.users".into(),
                "no user can do `api` and api.allow_unauthenticated is not set: the API would be unreachable or open",
            ));
        }
        let warnings = users
            .iter()
            .filter(|user| user.secret().is_some_and(|secret| secret.kind() == SecretKind::Sha256))
            .map(|user| {
                format!(
                    "auth: user {} has an unsalted sha256 password: argon2 is the form for a password a person chose",
                    user.name()
                )
            })
            .collect();
        Ok(Built { users, warnings })
    }

    fn check_names(&self, users: &[User]) -> Result<(), ConfigError> {
        let mut seen: Vec<&str> = Vec::new();
        for (index, user) in users.iter().enumerate() {
            if user.is_any() {
                continue;
            }
            if seen.contains(&user.name()) {
                return Err(match user.origin() {
                    Origin::Legacy => refused(
                        "auth.users".into(),
                        "a user is named like the one a legacy key (api.username, rtsp.username, the token) stands for",
                    ),
                    _ => refused(format!("auth.users[{index}]"), "the user name is used twice"),
                });
            }
            seen.push(user.name());
        }
        Ok(())
    }

    fn check_anonymous(&self, users: &[User], env: &Environment) -> Result<(), ConfigError> {
        if self.allow_anonymous {
            return Ok(());
        }
        for (index, user) in users.iter().enumerate().filter(|(_, u)| u.is_any() && u.origin() != Origin::Legacy) {
            let held = |action: Action| user.rules().as_slice().iter().any(|p| p.action() == action);
            let key = format!("auth.users[{index}]");
            if user.networks().is_empty() {
                if let Some(action) = Action::ALL.into_iter().find(|a| !OPEN_ACTIONS.contains(a) && held(*a)) {
                    return Err(refused(
                        key,
                        format!(
                            "an anonymous user (`any`, no ips) holds `{}`: write `ips`, or set auth.allow_anonymous: true",
                            action.as_str()
                        ),
                    ));
                }
            } else if env.api_beyond_loopback && held(Action::Api) {
                return Err(refused(
                    key,
                    "`any` holds `api` and the API listens beyond loopback: `ips` do not make that safe, set auth.allow_anonymous: true to accept it",
                ));
            }
        }
        Ok(())
    }
}

fn mapping_of<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    root.as_mapping()?.get(key)
}

/// The users `api.username`/`api.password`, `api.token`, `api.allow_unauthenticated`
/// (with nothing else), `rtsp.username`/`rtsp.password` and
/// `rtsp.local_auth: false` stand for, read from the file's root as the
/// configuration reader reads them.
pub fn legacy_users(root: &Value) -> Result<Vec<User>, ConfigError> {
    let text = |section: &str, key: &str| -> Option<String> {
        mapping_of(mapping_of(root, section)?, key)?.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
    };
    let flag = |section: &str, key: &str| mapping_of(mapping_of(root, section)?, key)?.as_bool();
    let wrap = |key: &str, result: Result<User, crate::credential::SecretError>| {
        result.map_err(|error| refused(key.into(), error.to_string()))
    };
    let mut users = Vec::new();
    if let (Some(user), Some(password)) = (text("api", "username"), text("api", "password")) {
        users.push(wrap("api.password", legacy::api_password(&user, &password))?);
    }
    if let Some(token) = text("api", "token") {
        users.push(wrap("api.token", legacy::api_token(&token))?);
    }
    if users.is_empty() && flag("api", "allow_unauthenticated") == Some(true) {
        users.push(wrap("api.allow_unauthenticated", legacy::api_open())?);
    }
    if let (Some(user), Some(password)) = (text("rtsp", "username"), text("rtsp", "password")) {
        users.push(wrap("rtsp.password", legacy::rtsp_password(&user, &password))?);
    }
    if flag("rtsp", "local_auth") == Some(false) {
        users.push(wrap("rtsp.local_auth", legacy::rtsp_local())?);
    }
    Ok(users)
}

/// The whole file's users: the `auth:` section (or none), the legacy keys,
/// the refusals.
pub fn from_root(root: &Value, env: &Environment) -> Result<Built, ConfigError> {
    let section = AuthSection::from_root(root)?.unwrap_or_default();
    section.build(legacy_users(root)?, env)
}

/// The `auth:` section of the configuration file's text, when it holds one
/// (the methods that ask another server are built from it).
pub fn section_from_text(text: &str) -> Result<Option<AuthSection>, ConfigError> {
    let root: Value = serde_norway::from_str(text).map_err(|_| refused("the file".into(), "is not valid YAML"))?;
    AuthSection::from_root(&root)
}

/// The users of the configuration file's text, with the refusals; the file
/// is read as YAML and nothing else of it is looked at.
pub fn from_text(text: &str, base_dir: Option<PathBuf>) -> Result<Built, ConfigError> {
    let root: Value = serde_norway::from_str(text).map_err(|_| refused("the file".into(), "is not valid YAML"))?;
    from_root(&root, &Environment::from_root(&root, base_dir))
}

#[cfg(test)]
#[path = "assemble_tests.rs"]
mod tests;
