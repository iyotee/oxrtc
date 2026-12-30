//! The `auth:` section: read from a parsed YAML value, every key checked, every
//! error naming the key and never the value.
//!
//! MediaMTX's own spellings are read too: a block of `authMethod`,
//! `authInternalUsers`, `authHTTPAddress`... pasted at the top level of the
//! file is the `auth:` key it names, and the entries of `authInternalUsers`
//! use the key names oxrtc's `users` use. Both spellings in one file are
//! refused.
//!
//! The keys of the sections later steps own (`http`, `jwt`, `fail`, `proxy`,
//! `links`, `query_token`, `signing_key`, `cache_ttl_s`) are checked for their
//! shape here and kept as written for those steps to read.

use std::collections::BTreeMap;

use oxrtc_core::auth::{IpNets, IpNetsError};
use serde_norway::{Mapping, Value};

use crate::permission::PermissionSpec;
use crate::user::{MAX_USERS, Roles, UserSpec};

/// Longest role name, in bytes.
pub const MAX_ROLE_NAME_BYTES: usize = 64;
/// Most roles.
pub const MAX_ROLES: usize = 64;
/// The longest `cache_ttl_s`: an hour.
pub const MAX_CACHE_TTL_S: u64 = 3600;
/// The largest `argon2_max_memory_kib` an operator may allow: 4 GiB.
pub const MAX_ARGON2_MEMORY_KIB: u64 = 4 * 1024 * 1024;

/// The keys of `auth:` and, in the second column, MediaMTX's top-level
/// spelling when it has one.
const ALIASES: [(&str, &str); 11] = [
    ("authMethod", "method"),
    ("authInternalUsers", "users"),
    ("authHTTPAddress", "http.url"),
    ("authHTTPFingerprint", "http.fingerprint"),
    ("authHTTPExclude", "http.exclude"),
    ("authJWTJWKS", "jwt.jwks"),
    ("authJWTJWKSFingerprint", "jwt.jwks_fingerprint"),
    ("authJWTClaimKey", "jwt.claim_key"),
    ("authJWTExclude", "jwt.exclude"),
    ("authJWTIssuer", "jwt.issuer"),
    ("authJWTAudience", "jwt.audience"),
];

const KEYS: [&str; 15] = [
    "method",
    "users",
    "roles",
    "users_file",
    "allow_anonymous",
    "argon2_max_memory_kib",
    "cache_ttl_s",
    "fail",
    "query_token",
    "trusted_proxies",
    "proxy",
    "signing_key",
    "links",
    "http",
    "jwt",
];

/// A key that is wrong, and what is wrong with it. Never the value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{key}: {problem}")]
pub struct ConfigError {
    /// The key, as the file spells it: `auth.users[2].pass`.
    pub key: String,
    /// What is wrong, in fixed words.
    pub problem: String,
}

fn bad<T>(key: impl Into<String>, problem: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError { key: key.into(), problem: problem.into() })
}

/// One method of `auth.method`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// The users of the file.
    Internal,
    /// A backend asked over HTTP.
    Http,
    /// JSON Web Tokens.
    Jwt,
}

/// The section, read.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthSection {
    /// `method`, in the order they are tried (default `[internal]`).
    pub methods: Vec<Method>,
    /// `users`, in order.
    pub users: Vec<UserSpec>,
    /// `roles`.
    pub roles: Roles,
    /// `users_file`, as written.
    pub users_file: Option<String>,
    /// `allow_anonymous`.
    pub allow_anonymous: bool,
    /// `argon2_max_memory_kib` (default 65536).
    pub argon2_max_memory_kib: u32,
    /// `trusted_proxies`.
    pub trusted_proxies: IpNets,
    /// The sections and keys later steps read, as written.
    pub other: BTreeMap<String, Value>,
}

impl Default for AuthSection {
    fn default() -> Self {
        Self {
            methods: vec![Method::Internal],
            users: Vec::new(),
            roles: Roles::new(),
            users_file: None,
            allow_anonymous: false,
            argon2_max_memory_kib: 64 * 1024,
            trusted_proxies: IpNets::default(),
            other: BTreeMap::new(),
        }
    }
}

impl AuthSection {
    /// Reads the file's root: the `auth:` mapping, or MediaMTX's top-level
    /// keys; `None` when the file has neither. Both is refused.
    pub fn from_root(root: &Value) -> Result<Option<Self>, ConfigError> {
        let Some(map) = root.as_mapping() else { return Ok(None) };
        let aliased: Vec<&str> =
            ALIASES.iter().map(|(alias, _)| *alias).filter(|alias| map.contains_key(Value::from(*alias))).collect();
        let section = map.get(Value::from("auth"));
        match (section, aliased.is_empty()) {
            (None, true) => Ok(None),
            (Some(value), true) => Self::parse(value).map(Some),
            (None, false) => Self::parse(&Value::Mapping(translate(map, &aliased)?)).map(Some),
            (Some(_), false) => bad(
                "auth",
                format!(
                    "{} is MediaMTX's spelling of an auth key: use one spelling",
                    aliased.first().copied().unwrap_or_default()
                ),
            ),
        }
    }

    /// Reads the `auth:` mapping.
    pub fn parse(value: &Value) -> Result<Self, ConfigError> {
        let Some(map) = value.as_mapping() else { return bad("auth", "must be a mapping") };
        for key in map.keys() {
            match key.as_str() {
                Some(name) if KEYS.contains(&name) => {}
                Some(name) => return bad(format!("auth.{}", printable(name)), "unknown key"),
                None => return bad("auth", "a key is not text"),
            }
        }
        let mut section = Self::default();
        if let Some(value) = map.get("method") {
            section.methods = methods(value)?;
        }
        if let Some(value) = map.get("users") {
            section.users = users(value)?;
        }
        if let Some(value) = map.get("roles") {
            section.roles = roles(value)?;
        }
        if let Some(value) = map.get("users_file") {
            section.users_file = Some(text("auth.users_file", value, 4096)?);
        }
        if let Some(value) = map.get("allow_anonymous") {
            section.allow_anonymous = boolean("auth.allow_anonymous", value)?;
        }
        if let Some(value) = map.get("argon2_max_memory_kib") {
            let kib = uint("auth.argon2_max_memory_kib", value, 8, MAX_ARGON2_MEMORY_KIB)?;
            section.argon2_max_memory_kib = u32::try_from(kib).unwrap_or(u32::MAX);
        }
        if let Some(value) = map.get("trusted_proxies") {
            let list = strings("auth.trusted_proxies", value)?;
            section.trusted_proxies = IpNets::parse(list.iter().map(String::as_str)).map_err(|error| ConfigError {
                key: network_key("auth.trusted_proxies", &error),
                problem: error.to_string(),
            })?;
        }
        if let Some(value) = map.get("cache_ttl_s") {
            uint("auth.cache_ttl_s", value, 0, MAX_CACHE_TTL_S)?;
        }
        for name in ["fail", "proxy", "links", "http", "jwt"] {
            if map.get(name).is_some_and(|value| !value.is_mapping()) {
                return bad(format!("auth.{name}"), "must be a mapping");
            }
        }
        if let Some(value) = map.get("query_token") {
            strings("auth.query_token", value)?;
        }
        for name in ["cache_ttl_s", "fail", "query_token", "proxy", "signing_key", "links", "http", "jwt"] {
            if let Some(value) = map.get(name) {
                section.other.insert(name.to_owned(), value.clone());
            }
        }
        section.check_methods()?;
        Ok(section)
    }

    /// A method needs what it reads from: a URL for `http`, a key for `jwt`.
    fn check_methods(&self) -> Result<(), ConfigError> {
        let sub = |name: &str, key: &str| -> Option<&Value> { self.other.get(name)?.as_mapping()?.get(key) };
        let filled = |value: Option<&Value>| value.is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()));
        if self.methods.contains(&Method::Http) && !filled(sub("http", "url")) {
            return bad("auth.http.url", "is required by method http");
        }
        let keyed =
            ["jwks", "jwks_file", "public_key_file", "secret", "secret_file"].iter().any(|k| filled(sub("jwt", k)))
                || sub("jwt", "issuer_discovery").and_then(Value::as_bool) == Some(true);
        if self.methods.contains(&Method::Jwt) && !keyed {
            return bad(
                "auth.jwt",
                "method jwt needs jwks, jwks_file, public_key_file, secret, secret_file or issuer_discovery",
            );
        }
        Ok(())
    }
}

/// MediaMTX's top-level keys as the `auth:` mapping they stand for.
fn translate(map: &Mapping, aliased: &[&str]) -> Result<Mapping, ConfigError> {
    let mut out = Mapping::new();
    for alias in aliased {
        let Some(value) = map.get(Value::from(*alias)) else { continue };
        let Some((_, target)) = ALIASES.iter().find(|(a, _)| a == alias) else { continue };
        match target.split_once('.') {
            None => {
                out.insert(Value::from(*target), value.clone());
            }
            Some((section, key)) => {
                let entry = out.entry(Value::from(section)).or_insert_with(|| Value::Mapping(Mapping::new()));
                if let Value::Mapping(inner) = entry {
                    let value = value.clone();
                    inner.insert(Value::from(key), value);
                }
            }
        }
    }
    Ok(out)
}

pub(crate) fn printable(name: &str) -> String {
    name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(40).collect()
}

fn network_key(base: &str, error: &IpNetsError) -> String {
    match error {
        IpNetsError::Entry { index, .. } => format!("{base}[{index}]"),
        IpNetsError::TooMany => base.to_owned(),
    }
}

pub(crate) fn text(key: &str, value: &Value, limit: usize) -> Result<String, ConfigError> {
    match value.as_str() {
        Some(text) if text.len() <= limit => Ok(text.to_owned()),
        Some(_) => bad(key, format!("is longer than {limit} bytes")),
        None => bad(key, "must be text"),
    }
}

pub(crate) fn boolean(key: &str, value: &Value) -> Result<bool, ConfigError> {
    value.as_bool().map_or_else(|| bad(key, "must be true or false"), Ok)
}

pub(crate) fn uint(key: &str, value: &Value, min: u64, max: u64) -> Result<u64, ConfigError> {
    match value.as_u64() {
        Some(n) if (min..=max).contains(&n) => Ok(n),
        Some(_) => bad(key, format!("must be from {min} to {max}")),
        None => bad(key, "must be a whole number"),
    }
}

/// One text or a list of texts.
fn strings(key: &str, value: &Value) -> Result<Vec<String>, ConfigError> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::String(one) => Ok(vec![one.clone()]),
        Value::Sequence(list) => {
            list.iter().enumerate().map(|(i, v)| text(&format!("{key}[{i}]"), v, 4096)).collect::<Result<Vec<_>, _>>()
        }
        _ => bad(key, "must be text or a list of text"),
    }
}

fn methods(value: &Value) -> Result<Vec<Method>, ConfigError> {
    let names = strings("auth.method", value)?;
    if names.is_empty() {
        return bad("auth.method", "names no method");
    }
    let mut out = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let method = match name.as_str() {
            "internal" => Method::Internal,
            "http" => Method::Http,
            "jwt" => Method::Jwt,
            _ => return bad(format!("auth.method[{index}]"), "must be internal, http or jwt"),
        };
        if out.contains(&method) {
            return bad(format!("auth.method[{index}]"), "is named twice");
        }
        out.push(method);
    }
    Ok(out)
}

pub(crate) fn only_keys(key: &str, map: &Mapping, allowed: &[&str]) -> Result<(), ConfigError> {
    for name in map.keys() {
        match name.as_str() {
            Some(name) if allowed.contains(&name) => {}
            Some(name) => return bad(format!("{key}.{}", printable(name)), "unknown key"),
            None => return bad(key, "a key is not text"),
        }
    }
    Ok(())
}

pub(crate) fn permissions(key: &str, value: &Value) -> Result<Vec<PermissionSpec>, ConfigError> {
    let Some(list) = value.as_sequence() else { return bad(key, "must be a list") };
    list.iter()
        .enumerate()
        .map(|(index, entry)| {
            let key = format!("{key}[{index}]");
            let Some(map) = entry.as_mapping() else { return bad(key, "must be a mapping") };
            only_keys(&key, map, &["action", "path", "except", "protocols"])?;
            let Some(action) = map.get("action") else { return bad(format!("{key}.action"), "is required") };
            let field = |name: &str| -> Result<Vec<String>, ConfigError> {
                map.get(name).map_or_else(|| Ok(Vec::new()), |v| strings(&format!("{key}.{name}"), v))
            };
            Ok(PermissionSpec {
                action: text(&format!("{key}.action"), action, 64)?,
                path: field("path")?,
                except: field("except")?,
                protocols: field("protocols")?,
            })
        })
        .collect()
}

fn users(value: &Value) -> Result<Vec<UserSpec>, ConfigError> {
    let Some(list) = value.as_sequence() else { return bad("auth.users", "must be a list") };
    if list.len() > MAX_USERS {
        return bad("auth.users", format!("holds more than {MAX_USERS} users"));
    }
    list.iter()
        .enumerate()
        .map(|(index, entry)| {
            let key = format!("auth.users[{index}]");
            let Some(map) = entry.as_mapping() else { return bad(key, "must be a mapping") };
            only_keys(&key, map, &["user", "pass", "ips", "roles", "permissions", "proxy_only"])?;
            let Some(name) = map.get("user") else { return bad(format!("{key}.user"), "is required") };
            let field = |name: &str| -> Result<Vec<String>, ConfigError> {
                map.get(name).map_or_else(|| Ok(Vec::new()), |v| strings(&format!("{key}.{name}"), v))
            };
            let pass = match map.get("pass") {
                None | Some(Value::Null) => None,
                Some(value) => Some(text(&format!("{key}.pass"), value, 1100)?),
            };
            Ok(UserSpec {
                user: text(&format!("{key}.user"), name, 1024)?,
                pass: pass.filter(|p| !p.is_empty()),
                ips: field("ips")?,
                roles: field("roles")?,
                permissions: map
                    .get("permissions")
                    .map_or_else(|| Ok(Vec::new()), |v| permissions(&format!("{key}.permissions"), v))?,
                proxy_only: map.get("proxy_only").map_or(Ok(false), |v| boolean(&format!("{key}.proxy_only"), v))?,
            })
        })
        .collect()
}

fn roles(value: &Value) -> Result<Roles, ConfigError> {
    let Some(map) = value.as_mapping() else { return bad("auth.roles", "must be a mapping") };
    if map.len() > MAX_ROLES {
        return bad("auth.roles", format!("holds more than {MAX_ROLES} roles"));
    }
    let mut out = Roles::new();
    for (name, list) in map {
        let Some(name) = name.as_str().filter(|n| !n.is_empty() && n.len() <= MAX_ROLE_NAME_BYTES) else {
            return bad("auth.roles", format!("a role name must be 1 to {MAX_ROLE_NAME_BYTES} bytes of text"));
        };
        out.insert(name.to_owned(), permissions(&format!("auth.roles.{}", printable(name)), list)?);
    }
    Ok(out)
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
