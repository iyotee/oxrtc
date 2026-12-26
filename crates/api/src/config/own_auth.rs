//! The credential a section of its own holds (`profiling:`, `metrics:`):
//! one rule for both, so that a server's internals are never open to
//! whoever can reach a port because a section was switched on.
//!
//! A section has a bearer token, a user name with its password, or neither;
//! with neither it is refused unless `allow_unauthenticated: true` says, in
//! the file, that an open one is wanted. The refusal names the keys of the
//! section it came from and never a value.

use super::ConfigError;
use crate::Auth;

/// What a section's credential keys hold.
pub(super) struct Own<'a> {
    /// The section's name, as its keys are spelled (`profiling`).
    pub section: &'a str,
    pub enabled: bool,
    pub token: Option<&'a String>,
    pub username: Option<&'a String>,
    pub password: Option<&'a String>,
    pub allow_unauthenticated: bool,
}

impl Own<'_> {
    /// Who may use the section: `None` while it is off.
    pub(super) fn auth(&self) -> Result<Option<Auth>, ConfigError> {
        let section = self.section;
        if !self.enabled {
            return Ok(None);
        }
        let basic = match (self.username, self.password) {
            (Some(user), Some(pass)) => Some((user.clone(), pass.clone())),
            (None, None) => None,
            (Some(_), None) => {
                return Err(ConfigError::Invalid(format!("{section}.username is set without {section}.password")));
            }
            (None, Some(_)) => {
                return Err(ConfigError::Invalid(format!("{section}.password is set without {section}.username")));
            }
        };
        if basic.is_none() && self.token.is_none() {
            return if self.allow_unauthenticated {
                Ok(Some(Auth::Unauthenticated))
            } else {
                Err(ConfigError::Invalid(format!(
                    "{section}.enabled is true without a credential: set {section}.token, or {section}.username and \
                     {section}.password, or {section}.allow_unauthenticated: true"
                )))
            };
        }
        Ok(Some(Auth::Credentials { basic, bearer: self.token.cloned() }))
    }
}
