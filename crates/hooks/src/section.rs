//! The whole `hooks:` section: the engine's own settings and every endpoint,
//! the written ones and the ones `hooks.streams` compiled into.

use std::collections::BTreeSet;
use std::net::IpAddr;

use crate::config::{ConfigError, Endpoint, MAX_ENDPOINTS, MAX_REGEXES, MAX_RULES, limits};
use crate::secret::Secret;

/// The default `hooks.server_name`.
pub const DEFAULT_SERVER_NAME: &str = "oxrtc";

/// The section, with every key at its default when it is not written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HooksConfig {
    /// `hooks.server_name`: what the envelope's `server.name` says.
    pub server_name: String,
    /// `hooks.keepalive_seconds`: 0 is off.
    pub keepalive_seconds: u32,
    /// `hooks.unwatched_seconds`: 0 is off.
    pub unwatched_seconds: u32,
    /// `hooks.source_failed_after`.
    pub source_failed_after: u32,
    /// `hooks.reader_kinds`: which kinds of consumer are readers; empty is the default list.
    pub reader_kinds: Vec<String>,
    /// `hooks.shutdown_flush_ms`.
    pub shutdown_flush_ms: u32,
    /// `hooks.max_in_flight`.
    pub max_in_flight: u32,
    /// `hooks.allow_self`.
    pub allow_self: bool,
    /// The written endpoints in name order, then the compiled ones in file order.
    pub endpoints: Vec<Endpoint>,
}

impl Default for HooksConfig {
    fn default() -> Self {
        Self {
            server_name: DEFAULT_SERVER_NAME.to_owned(),
            keepalive_seconds: limits::KEEPALIVE_SECONDS.0,
            unwatched_seconds: limits::UNWATCHED_SECONDS.0,
            source_failed_after: limits::SOURCE_FAILED_AFTER.0,
            reader_kinds: Vec::new(),
            shutdown_flush_ms: limits::SHUTDOWN_FLUSH_MS.0,
            max_in_flight: limits::MAX_IN_FLIGHT.0,
            allow_self: false,
            endpoints: Vec::new(),
        }
    }
}

/// What an endpoint's environment variables held at load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEnv {
    /// The endpoint's name.
    pub endpoint: String,
    /// `headers_env`: each header and its value.
    pub headers: Vec<(String, String)>,
    /// The signing secrets, the current one first.
    pub secrets: Vec<Secret>,
    /// Every value read, for the secret registry (no log line may print one).
    pub values: Vec<String>,
}

impl HooksConfig {
    /// Whether any endpoint is configured: with none the engine is not built.
    #[must_use]
    pub fn is_active(&self) -> bool {
        !self.endpoints.is_empty()
    }

    /// The limits that span endpoints: how many, how many regular expressions,
    /// and no name twice. Called once the endpoints are all in.
    ///
    /// # Errors
    /// The limit that is passed.
    pub fn check(&self) -> Result<(), ConfigError> {
        let written = self.endpoints.iter().filter(|e| !e.sugar).count();
        if written > MAX_ENDPOINTS {
            return Err(ConfigError::new("endpoints", format!("at most {MAX_ENDPOINTS} endpoints")));
        }
        if self.endpoints.len() > MAX_RULES {
            return Err(ConfigError::new(
                "streams",
                format!("at most {MAX_RULES} rules, endpoints and hooks.streams together"),
            ));
        }
        let regexes: usize = self.endpoints.iter().map(|e| e.streams.regex_count()).sum();
        if regexes > MAX_REGEXES {
            return Err(ConfigError::new(
                "streams",
                format!("at most {MAX_REGEXES} regular expressions in all the rules"),
            ));
        }
        let mut names = BTreeSet::new();
        for endpoint in &self.endpoints {
            if !names.insert(endpoint.name.as_str()) {
                return Err(ConfigError::new(
                    "endpoints",
                    "a name used twice (a stream's hook is named <stream>.<hook>)",
                ));
            }
        }
        Ok(())
    }

    /// Reads every environment variable the endpoints name; the file never
    /// holds a credential, the environment does.
    ///
    /// # Errors
    /// A variable that is not set or empty, a header value with a control
    /// character, a secret that is not one. The error names the variable and
    /// never says what it held.
    pub fn resolve_env(&self, env: &dyn Fn(&str) -> Option<String>) -> Result<Vec<ResolvedEnv>, ConfigError> {
        let mut out = Vec::new();
        for endpoint in &self.endpoints {
            let at = |key: &str| format!("endpoints.{}.{key}", endpoint.name);
            let read = |key: &str, variable: &str| -> Result<String, ConfigError> {
                match env(variable) {
                    Some(value) if !value.trim().is_empty() => Ok(value),
                    Some(_) => Err(ConfigError::new(at(key), format!("the environment variable {variable} is empty"))),
                    None => Err(ConfigError::new(at(key), format!("the environment variable {variable} is not set"))),
                }
            };
            let mut resolved = ResolvedEnv {
                endpoint: endpoint.name.clone(),
                headers: Vec::new(),
                secrets: Vec::new(),
                values: Vec::new(),
            };
            for (header, variable) in &endpoint.headers_env {
                let value = read("headers_env", variable)?;
                let value = value.trim().to_owned();
                if value.bytes().any(|b| (b < b' ' && b != b'\t') || b == 0x7f)
                    || value.len() > crate::config::MAX_HEADER_VALUE
                {
                    return Err(ConfigError::new(
                        at("headers_env"),
                        format!("the value of {variable} is over 1024 bytes or holds a control character"),
                    ));
                }
                resolved.values.push(value.clone());
                resolved.headers.push((header.clone(), value));
            }
            for (key, variable) in
                [("secret_env", &endpoint.secret_env), ("secret_env_next", &endpoint.secret_env_next)]
            {
                let Some(variable) = variable else { continue };
                let text = read(key, variable)?;
                let secret = Secret::parse(&text).map_err(|e| {
                    ConfigError::new(at(key), format!("the value of {variable} is not a signing secret: {e}"))
                })?;
                resolved.values.push(text.trim().to_owned());
                resolved.secrets.push(secret);
            }
            out.push(resolved);
        }
        Ok(out)
    }

    /// Refuses an endpoint that calls one of this server's own listeners
    /// (`hooks.allow_self` lifts it): a hook that causes the events it
    /// listens to is a loop. Only a literal address is judged here: the host
    /// is a loopback or unspecified address or `localhost` (in any spelling), or
    /// the listener's own host, on
    /// the listener's port.
    ///
    /// # Errors
    /// The first endpoint that does.
    pub fn check_self(&self, listeners: &[(String, u16)]) -> Result<(), ConfigError> {
        if self.allow_self {
            return Ok(());
        }
        for endpoint in &self.endpoints {
            let (host, port) = endpoint.url.authority();
            for (listen_host, listen_port) in listeners {
                if *listen_port == port && same_host(host, listen_host) {
                    return Err(ConfigError::new(
                        format!("endpoints.{}.url", endpoint.name),
                        "calls one of this server's own listeners: its events would cause themselves \
                         (hooks.allow_self: true allows it)",
                    ));
                }
            }
        }
        Ok(())
    }
}

/// A literal host as one spelling: without brackets, case or a trailing dot,
/// an IPv4 address written inside IPv6 as the IPv4 address it is.
fn canonical(host: &str) -> String {
    let host = host.trim_matches(['[', ']']).trim_end_matches('.').to_ascii_lowercase();
    host.parse::<IpAddr>().map_or(host, |ip| ip.to_canonical().to_string())
}

/// Loopback, `localhost`, or the unspecified address: a connection to any of
/// them stays on this machine.
fn is_local(host: &str) -> bool {
    host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified())
}

/// Whether a literal host can be the listener's own address.
fn same_host(host: &str, listen: &str) -> bool {
    let (host, listen) = (canonical(host), canonical(listen));
    host == listen || (is_local(&host) && (listen.is_empty() || is_local(&listen)))
}

#[cfg(test)]
#[path = "section_tests.rs"]
mod tests;
