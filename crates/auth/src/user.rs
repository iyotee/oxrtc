//! A user: who may ask, from where, with what proof, and for what.
//!
//! The shape is MediaMTX's `authInternalUsers` entry (`user`, `pass`, `ips`,
//! `permissions`), with `roles` expanded when the file is read and
//! `proxy_only` for a user a trusted proxy names and who has no password.
//! The name `any` is anyone: no credential is checked, a wrong password does
//! not matter (MediaMTX's reading, kept so a pasted configuration means what
//! it meant there).

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use oxrtc_core::auth::{IpNets, IpNetsError};

use crate::credential::{Options, Secret, SecretError};
use crate::pattern::RegexBudget;
use crate::permission::{MAX_PERMISSIONS, Permission, PermissionError, PermissionSpec, Rules};

/// The user name that means everyone.
pub const ANY: &str = "any";
/// The name a grant carries for the "any" users.
pub const ANONYMOUS: &str = "anonymous";
/// Longest user name, in bytes.
pub const MAX_NAME_BYTES: usize = 256;
/// Most users in one configuration, files included.
pub const MAX_USERS: usize = 256;

/// Why a user is refused. Never quotes a password, a hash or a path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UserError {
    /// No name.
    #[error("the user name is empty")]
    EmptyName,
    /// More than 256 bytes.
    #[error("the user name is longer than {MAX_NAME_BYTES} bytes")]
    NameTooLong,
    /// A colon or a control character: Basic could not carry it.
    #[error("the user name holds a colon or a control character")]
    BadName,
    /// "any" with a password.
    #[error("the user `any` is anyone: it takes no password")]
    PasswordOnAny,
    /// A named user with neither a password nor `proxy_only`.
    #[error("a user needs `pass`, or `proxy_only: true`")]
    NoCredential,
    /// A password and `proxy_only` on one user.
    #[error("`proxy_only` is for a user with no password")]
    PasswordOnProxyUser,
    /// `pass:` refused (which line and why is the secret's own error).
    #[error("pass: {0}")]
    Secret(SecretError),
    /// `ips:` refused.
    #[error("ips: {0}")]
    Networks(IpNetsError),
    /// A role no `roles:` entry defines.
    #[error("roles: entry {0} names no defined role")]
    UnknownRole(usize),
    /// More than 64 permissions with the roles expanded.
    #[error("more than {MAX_PERMISSIONS} permissions, roles included")]
    TooManyPermissions,
    /// Permission number `index` (roles first) is refused.
    #[error("permissions: entry {index}: {error}")]
    Permission {
        /// Its place, roles' permissions first.
        index: usize,
        /// What is wrong.
        error: PermissionError,
    },
}

/// What a user proves itself with.
#[derive(Debug, Clone)]
pub enum Credential {
    /// Nothing: the user `any`, or one a trusted proxy names.
    None,
    /// A password, checked against the user name that came with it.
    Password(Arc<Secret>),
    /// A token that is the user's whole credential (`api.token`).
    Token(Arc<Secret>),
}

/// Where a user came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// `auth.users`.
    Config,
    /// `auth.users_file`.
    File,
    /// A legacy key (`api.username`, `rtsp.password`, `api.token`...).
    Legacy,
}

/// A user, built.
#[derive(Debug, Clone)]
pub struct User {
    name: Arc<str>,
    credential: Credential,
    networks: IpNets,
    rules: Arc<Rules>,
    proxy_only: bool,
    fingerprint: u64,
    origin: Origin,
}

impl User {
    /// A user from its parts: what the legacy keys and the other methods
    /// build. `fingerprint` tells two versions of the same user apart.
    pub fn from_parts(
        name: &str,
        credential: Credential,
        networks: IpNets,
        rules: Rules,
        proxy_only: bool,
        fingerprint: u64,
        origin: Origin,
    ) -> Self {
        Self { name: name.into(), credential, networks, rules: Arc::new(rules), proxy_only, fingerprint, origin }
    }

    /// The configured name (`any` for everyone).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The user is `any`.
    pub fn is_any(&self) -> bool {
        &*self.name == ANY
    }

    /// What it proves itself with.
    pub fn credential(&self) -> &Credential {
        &self.credential
    }

    /// The addresses it may ask from (empty: any).
    pub fn networks(&self) -> &IpNets {
        &self.networks
    }

    /// Its permissions, roles expanded.
    pub fn rules(&self) -> &Arc<Rules> {
        &self.rules
    }

    /// A trusted proxy names this user and it has no password.
    pub fn is_proxy_only(&self) -> bool {
        self.proxy_only
    }

    /// Tells a changed user from an unchanged one at a reload.
    pub fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    /// Where it came from.
    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// The secret the user is checked against, whichever kind of credential.
    pub fn secret(&self) -> Option<&Arc<Secret>> {
        match &self.credential {
            Credential::Password(secret) | Credential::Token(secret) => Some(secret),
            Credential::None => None,
        }
    }
}

/// A user as the file wrote it. `Debug` hides `pass`.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct UserSpec {
    /// `user:`.
    pub user: String,
    /// `pass:`, the line as written.
    pub pass: Option<String>,
    /// `ips:`.
    pub ips: Vec<String>,
    /// `roles:`.
    pub roles: Vec<String>,
    /// `permissions:`.
    pub permissions: Vec<PermissionSpec>,
    /// `proxy_only:`.
    pub proxy_only: bool,
}

impl std::fmt::Debug for UserSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserSpec")
            .field("user", &self.user)
            .field("pass", &self.pass.as_ref().map(|_| "***"))
            .field("ips", &self.ips)
            .field("roles", &self.roles)
            .field("permissions", &self.permissions)
            .field("proxy_only", &self.proxy_only)
            .finish()
    }
}

/// The named permission lists of `roles:`.
pub type Roles = BTreeMap<String, Vec<PermissionSpec>>;

impl UserSpec {
    /// Builds the user: reads its secret, its networks and its permissions,
    /// roles first, counting regular expressions in `budget`.
    pub fn build(
        &self,
        roles: &Roles,
        options: &Options,
        budget: &mut RegexBudget,
        origin: Origin,
    ) -> Result<User, UserError> {
        let name = self.user.as_str();
        if name.is_empty() {
            return Err(UserError::EmptyName);
        }
        if name.len() > MAX_NAME_BYTES {
            return Err(UserError::NameTooLong);
        }
        if name.chars().any(|c| c == ':' || c.is_control()) {
            return Err(UserError::BadName);
        }
        let any = name == ANY;
        let credential = match (&self.pass, any, self.proxy_only) {
            (Some(_), true, _) => return Err(UserError::PasswordOnAny),
            (Some(_), false, true) => return Err(UserError::PasswordOnProxyUser),
            (Some(line), false, false) => {
                Credential::Password(Arc::new(Secret::parse(line, options).map_err(UserError::Secret)?))
            }
            (None, true, _) | (None, false, true) => Credential::None,
            (None, false, false) => return Err(UserError::NoCredential),
        };
        let networks = IpNets::parse(self.ips.iter().map(String::as_str)).map_err(UserError::Networks)?;
        let mut specs: Vec<&PermissionSpec> = Vec::new();
        for (index, role) in self.roles.iter().enumerate() {
            specs.extend(roles.get(role).ok_or(UserError::UnknownRole(index))?);
        }
        specs.extend(&self.permissions);
        if specs.len() > MAX_PERMISSIONS {
            return Err(UserError::TooManyPermissions);
        }
        let permissions = specs
            .into_iter()
            .enumerate()
            .map(|(index, spec)| {
                Permission::build(spec, budget).map_err(|error| UserError::Permission { index, error })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut hasher = DefaultHasher::new();
        (self, roles_of(self, roles)).hash(&mut hasher);
        Ok(User::from_parts(
            name,
            credential,
            networks,
            Rules::new(permissions),
            self.proxy_only,
            hasher.finish(),
            origin,
        ))
    }
}

/// The permission specs the roles of `spec` stand for, so that a change to a
/// role changes the fingerprint of the users that hold it.
fn roles_of<'a>(spec: &UserSpec, roles: &'a Roles) -> Vec<&'a PermissionSpec> {
    spec.roles.iter().filter_map(|role| roles.get(role)).flatten().collect()
}

#[cfg(test)]
#[path = "user_tests.rs"]
mod tests;
