//! A permission: an action on some streams, through some protocols.
//!
//! MediaMTX's is `{action, path}`. oxrtc adds `except` (the streams it does
//! not cover: MediaMTX has no deny and a regular expression has no
//! look-ahead to write one) and `protocols` (only through these). A path on
//! an action that names no stream is refused when the file is read, where
//! MediaMTX ignores it: an operator who wrote `{action: metrics, path: cam1}`
//! meant something the server cannot do.

use std::sync::Arc;

use oxrtc_core::auth::{Action, Protocol, Scope};

use crate::pattern::{Pattern, PatternError, RegexBudget};

/// Most permissions one user holds, roles expanded.
pub const MAX_PERMISSIONS: usize = 64;
/// Most entries in a `path`, an `except` or a `protocols` list.
pub const MAX_LIST: usize = 64;

/// Why a permission is refused. Never quotes the text read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PermissionError {
    /// Not one of the ten action names.
    #[error("unknown action")]
    UnknownAction,
    /// Not one of the seven protocol names.
    #[error("unknown protocol")]
    UnknownProtocol,
    /// A `path` or an `except` on an action that names no stream.
    #[error("this action names no stream: it takes no path or except")]
    PathOnPathlessAction,
    /// More than 64 entries in one list.
    #[error("more than {MAX_LIST} entries in a list")]
    TooLong,
    /// A path pattern is refused.
    #[error("path: {0}")]
    Pattern(PatternError),
    /// An `except` pattern is refused.
    #[error("except: {0}")]
    Except(PatternError),
}

/// A permission as the file wrote it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct PermissionSpec {
    /// `action:`.
    pub action: String,
    /// `path:`, one entry or a list; empty means any stream.
    pub path: Vec<String>,
    /// `except:`.
    pub except: Vec<String>,
    /// `protocols:`; empty means all of them.
    pub protocols: Vec<String>,
}

/// A permission, compiled.
#[derive(Debug, Clone)]
pub struct Permission {
    action: Action,
    paths: Vec<Pattern>,
    except: Vec<Pattern>,
    protocols: Vec<Protocol>,
}

impl Permission {
    /// Compiles `spec`, counting its regular expressions in `budget`.
    pub fn build(spec: &PermissionSpec, budget: &mut RegexBudget) -> Result<Self, PermissionError> {
        let action = Action::parse(&spec.action).ok_or(PermissionError::UnknownAction)?;
        if spec.path.len() > MAX_LIST || spec.except.len() > MAX_LIST || spec.protocols.len() > MAX_LIST {
            return Err(PermissionError::TooLong);
        }
        let has_path = spec.path.iter().any(|p| !p.is_empty()) || !spec.except.is_empty();
        if has_path && !action.needs_path() {
            return Err(PermissionError::PathOnPathlessAction);
        }
        let paths = if spec.path.is_empty() {
            vec![Pattern::Any]
        } else {
            spec.path
                .iter()
                .map(|p| Pattern::parse(p, budget))
                .collect::<Result<_, _>>()
                .map_err(PermissionError::Pattern)?
        };
        let except = spec
            .except
            .iter()
            .map(|p| Pattern::parse(p, budget))
            .collect::<Result<_, _>>()
            .map_err(PermissionError::Except)?;
        let mut protocols = Vec::new();
        for name in &spec.protocols {
            let protocol = Protocol::parse(name).ok_or(PermissionError::UnknownProtocol)?;
            if !protocols.contains(&protocol) {
                protocols.push(protocol);
            }
        }
        Ok(Self { action, paths, except, protocols })
    }

    /// The action the permission names (it may cover more: see
    /// [`Action::covers`]).
    pub fn action(&self) -> Action {
        self.action
    }

    /// Whether the permission lets a request for `action` on `path` through
    /// `protocol` pass.
    pub fn matches(&self, action: Action, path: &str, protocol: Protocol) -> bool {
        self.action.covers(action)
            && self.covers_protocol(protocol)
            && self.paths.iter().any(|pattern| pattern.matches(path))
            && !self.except.iter().any(|pattern| pattern.matches(path))
    }

    /// Whether the permission lets `action` through `protocol` pass on every
    /// stream: a `path` that takes any name and no `except`.
    pub fn everywhere(&self, action: Action, protocol: Protocol) -> bool {
        self.action.covers(action)
            && self.covers_protocol(protocol)
            && self.except.is_empty()
            && self.paths.iter().any(Pattern::is_any)
    }

    /// Whether the permission applies to `protocol` at all.
    pub fn covers_protocol(&self, protocol: Protocol) -> bool {
        self.protocols.is_empty() || self.protocols.contains(&protocol)
    }
}

/// A user's permissions, roles expanded: what a grant answers from.
#[derive(Debug, Clone, Default)]
pub struct Rules(Vec<Permission>);

impl Rules {
    /// The rules of `permissions`.
    pub fn new(permissions: Vec<Permission>) -> Self {
        Self(permissions)
    }

    /// The permissions, in the order they were written.
    pub fn as_slice(&self) -> &[Permission] {
        &self.0
    }

    /// The first permission that lets the request pass, by its place.
    pub fn find(&self, action: Action, path: &str, protocol: Protocol) -> Option<usize> {
        self.0.iter().position(|permission| permission.matches(action, path, protocol))
    }

    /// Whether any permission applies to `protocol`.
    pub fn covers_protocol(&self, protocol: Protocol) -> bool {
        self.0.iter().any(|permission| permission.covers_protocol(protocol))
    }

    /// This set as the scope of a grant.
    pub fn into_scope(self) -> Arc<dyn Scope> {
        Arc::new(self)
    }
}

impl Scope for Rules {
    fn everywhere(&self, action: Action, protocol: Protocol) -> bool {
        self.0.iter().any(|permission| permission.everywhere(action, protocol))
    }

    fn allows(&self, action: Action, path: &str, protocol: Protocol) -> bool {
        self.find(action, path, protocol).is_some()
    }

    fn actions(&self) -> Vec<Action> {
        // Every action a rule lets pass, the implied ones included.
        Action::ALL.into_iter().filter(|wanted| self.0.iter().any(|p| p.action().covers(*wanted))).collect()
    }
}

#[cfg(test)]
#[path = "permission_tests.rs"]
mod tests;
