//! `profiling:` (oxrtc only, D152): the `/debug/pprof` routes and where they
//! are served.
//!
//! MediaMTX 1.21.3 has `pprof: yes` and `pprofAddress` (`:9999`), and its
//! default lets a loopback caller profile with no credential (measured: the
//! `pprof` action is open to 127.0.0.1 under the default `authInternalUsers`).
//! go2rtc 1.9.15 has `/api/stack` and no profiler. oxrtc has its own
//! credential for the profiler and no default that opens it: the section is
//! off, and on it asks for a token, a user name and password, or an explicit
//! `allow_unauthenticated`.

use serde_norway::Value;

use super::ConfigError;
use super::yaml::{bounded, invalid, optional, scalar};
use crate::Auth;

/// The longest capture a request may ask for, and the default of
/// `profiling.max_seconds`.
pub const MAX_PROFILE_SECONDS: usize = 60;

/// The keys of the section, for the documentation test.
pub const PROFILING_KEYS: [&str; 9] =
    ["enabled", "listen", "token", "username", "password", "max_seconds", "allow_unauthenticated", "sampler", "hz"];

/// The sampling rate of `profiling.hz` when it is not set.
pub const DEFAULT_PROFILE_HZ: usize = 99;
/// The highest `profiling.hz`.
pub const MAX_PROFILE_HZ: usize = 1000;

/// `profiling.sampler`: what `profile?seconds=N` records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SamplerKind {
    /// Busy time per span (the `prof_span!` sites), on every platform.
    #[default]
    Spans,
    /// A signal-based CPU sampler of every thread's stack, so that code with
    /// no span is seen: Linux and macOS, in a build with the
    /// `profiling-sampler` feature only (D170).
    Native,
}

/// `profiling:`.
#[derive(Clone, PartialEq, Eq)]
pub struct ProfilingSection {
    /// `profiling.enabled` (default `false`): whether the routes exist.
    pub enabled: bool,
    /// `profiling.listen`: empty, the routes are on the API's own listener
    /// under `/debug/pprof`; an address, a listener of its own (MediaMTX's
    /// `pprofAddress`) that serves them and nothing else.
    pub listen: String,
    /// `profiling.token`: a bearer token for the profiler alone.
    pub token: Option<String>,
    /// `profiling.username`: HTTP Basic, with `password`.
    pub username: Option<String>,
    /// `profiling.password`.
    pub password: Option<String>,
    /// `profiling.max_seconds` (1 to 60, default 60): the longest capture.
    pub max_seconds: usize,
    /// `profiling.allow_unauthenticated` (default `false`): the explicit
    /// opt-in to a profiler without a credential.
    pub allow_unauthenticated: bool,
    /// `profiling.sampler` (default `spans`): `native` is refused at start
    /// on a build without the sampler and on Windows.
    pub sampler: SamplerKind,
    /// `profiling.hz` (1 to 1,000, default 99): the native sampler's rate.
    pub hz: usize,
}

impl Default for ProfilingSection {
    fn default() -> Self {
        Self {
            enabled: false,
            listen: String::new(),
            token: None,
            username: None,
            password: None,
            max_seconds: MAX_PROFILE_SECONDS,
            allow_unauthenticated: false,
            sampler: SamplerKind::Spans,
            hz: DEFAULT_PROFILE_HZ,
        }
    }
}

impl std::fmt::Debug for ProfilingSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfilingSection")
            .field("enabled", &self.enabled)
            .field("listen", &self.listen)
            .field("token", &self.token.as_ref().map(|_| "***"))
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("max_seconds", &self.max_seconds)
            .field("allow_unauthenticated", &self.allow_unauthenticated)
            .field("sampler", &self.sampler)
            .field("hz", &self.hz)
            .finish()
    }
}

impl ProfilingSection {
    /// Who may profile: `None` when the section is off. Refuses
    /// `sampler: native` where this build cannot sample, a half credential, and a profiler with no credential at all unless
    /// `allow_unauthenticated` is set (`profiling.enabled` is not enough to
    /// open the server's internals to whoever can reach the port).
    pub fn auth(&self) -> Result<Option<Auth>, ConfigError> {
        if !self.enabled {
            return Ok(None);
        }
        let basic = match (&self.username, &self.password) {
            (Some(user), Some(pass)) => Some((user.clone(), pass.clone())),
            (None, None) => None,
            (Some(_), None) => {
                return Err(ConfigError::Invalid("profiling.username is set without profiling.password".into()));
            }
            (None, Some(_)) => {
                return Err(ConfigError::Invalid("profiling.password is set without profiling.username".into()));
            }
        };
        if self.sampler == SamplerKind::Native {
            // Refused at the start, with the reason, on a build that cannot
            // sample: a profiler that answers 501 to every request is a
            // configuration the operator did not mean (`--check` says it too).
            if let Some(reason) = oxrtc_diag::unavailable_reason() {
                return Err(ConfigError::Invalid(format!("profiling.sampler is native: {reason}")));
            }
        }
        if basic.is_none() && self.token.is_none() {
            return if self.allow_unauthenticated {
                Ok(Some(Auth::Unauthenticated))
            } else {
                Err(ConfigError::Invalid(
                    "profiling.enabled is true without a credential: set profiling.token, or profiling.username and \
                     profiling.password, or profiling.allow_unauthenticated: true"
                        .into(),
                ))
            };
        }
        Ok(Some(Auth::Credentials { basic, bearer: self.token.clone() }))
    }
}

fn flag(value: &Value, path: &str) -> Result<bool, ConfigError> {
    match value {
        Value::Bool(b) => Ok(*b),
        Value::Null => Ok(false),
        _ => Err(invalid(path, "true or false")),
    }
}

fn sampler(value: &Value, path: &str) -> Result<SamplerKind, ConfigError> {
    match scalar(value, path)?.as_deref().map(str::trim) {
        None | Some("" | "spans") => Ok(SamplerKind::Spans),
        Some("native") => Ok(SamplerKind::Native),
        Some(_) => Err(invalid(path, "spans or native")),
    }
}

pub(super) fn key(section: &mut ProfilingSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "enabled" => section.enabled = flag(value, path)?,
        "listen" => section.listen = scalar(value, path)?.map(|l| l.trim().to_owned()).unwrap_or_default(),
        "token" => section.token = optional(value, path)?,
        "username" => section.username = optional(value, path)?,
        "password" => section.password = optional(value, path)?,
        "max_seconds" => {
            section.max_seconds = bounded(value, path, MAX_PROFILE_SECONDS)?.unwrap_or(MAX_PROFILE_SECONDS)
        }
        "allow_unauthenticated" => section.allow_unauthenticated = flag(value, path)?,
        "sampler" => section.sampler = sampler(value, path)?,
        "hz" => section.hz = bounded(value, path, MAX_PROFILE_HZ)?.unwrap_or(DEFAULT_PROFILE_HZ),
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
#[path = "profiling_tests.rs"]
mod tests;
