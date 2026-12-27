//! A token's payload read into who the token speaks for and what it allows.
//!
//! The reader is strict where a lenient one is a hole: a claim of the wrong
//! type is a refusal (not a default), a key twice is a refusal
//! ([`super::json`]), and an object in the permissions claim carrying a field
//! this reader does not know is a refusal rather than a rule that quietly
//! means less than its author wrote.

use std::net::IpAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use super::json::{self, JsonError};

/// The claim that binds a token to networks (oxrtc's).
pub const IPS_CLAIM: &str = "oxrtc_ips";
/// The most permissions in one token.
pub const MAX_PERMISSIONS: usize = 64;
/// The most entries in one list inside a permission, and in `oxrtc_ips`.
pub const MAX_LIST: usize = 64;
/// The longest pattern, in bytes (the engine's bound, 3.6 rule 6).
pub const MAX_PATTERN_BYTES: usize = 256;
/// The longest `sub`, in bytes.
pub const MAX_SUBJECT_BYTES: usize = 256;
/// The user name of a token that has no `sub`.
pub const ANONYMOUS_SUBJECT: &str = "jwt";

/// The action names a permission may carry (`Action::as_str` of the contract).
pub const ACTIONS: [&str; 10] =
    ["publish", "read", "playback", "api", "metrics", "pprof", "streams", "config", "talk", "record"];
/// The protocol names a permission may carry (`Protocol` of the contract).
pub const PROTOCOLS: [&str; 7] = ["rtsp", "rtmp", "hls", "webrtc", "srt", "moq", "http"];

/// What the configuration asks of a token's claims.
#[derive(Debug, Clone)]
pub struct Policy {
    /// The `iss` the token must carry, when set.
    pub issuer: Option<String>,
    /// The `aud` the token must name (alone or in a list), when set.
    pub audience: Option<String>,
    /// The slack on `exp`, `nbf` and `iat`.
    pub leeway: Duration,
    /// Refuse a token without `exp` (MediaMTX takes it).
    pub require_exp: bool,
    /// The claims that may hold the permissions, in order; the first present
    /// one is read.
    pub claim_keys: Vec<String>,
}

/// One rule of a token's permissions claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permission {
    /// One of [`ACTIONS`].
    pub action: String,
    /// The path patterns, `""` for any (MediaMTX's reading). Never empty.
    pub paths: Vec<String>,
    /// The patterns that are denied even when `paths` matches.
    pub except: Vec<String>,
    /// The protocols the rule covers, one of [`PROTOCOLS`] each; empty means all.
    pub protocols: Vec<String>,
}

/// Who a verified token speaks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// The `sub`, or [`ANONYMOUS_SUBJECT`].
    pub user: String,
    /// When the token ends (`exp`), if it says.
    pub expires_at: Option<SystemTime>,
    /// What the token allows.
    pub permissions: Vec<Permission>,
    /// The networks the token is bound to (`oxrtc_ips`), as written; empty
    /// means any address.
    pub networks: Vec<String>,
}

/// Why a payload was refused. The texts follow golang-jwt's where MediaMTX
/// has one for the case.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClaimsError {
    /// The payload is not one JSON object without a repeated key.
    #[error("token payload is not a valid JSON object: {0}")]
    Payload(JsonError),
    /// A claim has the wrong JSON type or an unusable value.
    #[error("claim '{0}' is invalid")]
    Invalid(&'static str),
    /// `require_exp` and no `exp`.
    #[error("token is missing required claim: exp")]
    ExpMissing,
    /// `exp` has passed.
    #[error("token is expired")]
    Expired,
    /// `nbf` is in the future.
    #[error("token is not valid yet")]
    NotYetValid,
    /// `iat` is in the future.
    #[error("token used before issued")]
    IssuedInTheFuture,
    /// `iss` differs from the configured issuer.
    #[error("token has invalid issuer")]
    Issuer,
    /// The configured audience is not in `aud`.
    #[error("token has invalid audience")]
    Audience,
    /// None of the permission claims is in the token.
    #[error("claim '{0}' not found inside JWT")]
    PermissionsMissing(String),
    /// The permissions claim is present and unreadable; says why, never
    /// quotes it.
    #[error("the permissions claim is invalid: {0}")]
    Permissions(&'static str),
}

/// Reads `payload` against `policy` at `now`.
pub fn read(payload: &[u8], policy: &Policy, now: SystemTime) -> Result<Identity, ClaimsError> {
    let object = json::parse_object(payload).map_err(ClaimsError::Payload)?;

    let exp = numeric_date(&object, "exp")?;
    let nbf = numeric_date(&object, "nbf")?;
    let iat = numeric_date(&object, "iat")?;
    if exp.is_none() && policy.require_exp {
        return Err(ClaimsError::ExpMissing);
    }
    if let Some(exp) = exp {
        // golang-jwt: valid while now < exp + leeway
        if exp.checked_add(policy.leeway).is_none_or(|limit| now >= limit) {
            return Err(ClaimsError::Expired);
        }
    }
    if let Some(nbf) = nbf
        && now.checked_add(policy.leeway).is_none_or(|ahead| ahead < nbf)
    {
        return Err(ClaimsError::NotYetValid);
    }
    if let Some(iat) = iat
        && now.checked_add(policy.leeway).is_none_or(|ahead| ahead < iat)
    {
        return Err(ClaimsError::IssuedInTheFuture);
    }
    let issuer = string_claim(&object, "iss")?;
    if let Some(wanted) = &policy.issuer
        && issuer.as_deref() != Some(wanted.as_str())
    {
        return Err(ClaimsError::Issuer);
    }
    let audience = audiences(&object)?;
    if let Some(wanted) = &policy.audience
        && !audience.iter().any(|a| a == wanted)
    {
        return Err(ClaimsError::Audience);
    }
    let subject = string_claim(&object, "sub")?;
    if let Some(subject) = &subject
        && (subject.len() > MAX_SUBJECT_BYTES || subject.chars().any(char::is_control))
    {
        return Err(ClaimsError::Invalid("sub"));
    }
    Ok(Identity {
        user: subject.filter(|s| !s.is_empty()).unwrap_or_else(|| ANONYMOUS_SUBJECT.to_owned()),
        expires_at: exp,
        permissions: permissions(&object, &policy.claim_keys)?,
        networks: networks(&object)?,
    })
}

fn numeric_date(object: &Map<String, Value>, name: &'static str) -> Result<Option<SystemTime>, ClaimsError> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => {
            let seconds = number.as_f64().filter(|s| s.abs() <= 1e12).ok_or(ClaimsError::Invalid(name))?;
            let span = Duration::try_from_secs_f64(seconds.abs()).map_err(|_| ClaimsError::Invalid(name))?;
            let moment = if seconds >= 0.0 { UNIX_EPOCH.checked_add(span) } else { UNIX_EPOCH.checked_sub(span) };
            moment.map(Some).ok_or(ClaimsError::Invalid(name))
        }
        Some(_) => Err(ClaimsError::Invalid(name)),
    }
}

fn string_claim(object: &Map<String, Value>, name: &'static str) -> Result<Option<String>, ClaimsError> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(ClaimsError::Invalid(name)),
    }
}

fn audiences(object: &Map<String, Value>) -> Result<Vec<String>, ClaimsError> {
    match object.get("aud") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(one)) => Ok(vec![one.clone()]),
        Some(Value::Array(many)) => {
            many.iter().map(|item| item.as_str().map(str::to_owned).ok_or(ClaimsError::Invalid("aud"))).collect()
        }
        Some(_) => Err(ClaimsError::Invalid("aud")),
    }
}

/// A string or a non-empty array of strings, each within `MAX_PATTERN_BYTES`.
fn strings(value: &Value, what: &'static str, allow_empty_text: bool) -> Result<Vec<String>, ClaimsError> {
    let list: Vec<&Value> = match value {
        Value::String(_) => vec![value],
        Value::Array(items) if !items.is_empty() && items.len() <= MAX_LIST => items.iter().collect(),
        _ => return Err(ClaimsError::Permissions(what)),
    };
    list.into_iter()
        .map(|item| match item {
            Value::String(text)
                if text.len() <= MAX_PATTERN_BYTES
                    && !text.chars().any(char::is_control)
                    && (allow_empty_text || !text.is_empty()) =>
            {
                Ok(text.clone())
            }
            _ => Err(ClaimsError::Permissions(what)),
        })
        .collect()
}

fn permission(value: &Value) -> Result<Permission, ClaimsError> {
    let Value::Object(fields) = value else { return Err(ClaimsError::Permissions("a rule is not an object")) };
    if fields.keys().any(|k| !matches!(k.as_str(), "action" | "path" | "except" | "protocols")) {
        return Err(ClaimsError::Permissions("a rule has a field this server does not know"));
    }
    let action = match fields.get("action") {
        Some(Value::String(name)) if ACTIONS.contains(&name.as_str()) => name.clone(),
        _ => return Err(ClaimsError::Permissions("a rule has no known action")),
    };
    let paths = match fields.get("path") {
        None => vec![String::new()],
        Some(value) => strings(value, "a rule's path is not a pattern or a list of patterns", true)?,
    };
    let except = match fields.get("except") {
        None => Vec::new(),
        Some(value) => strings(value, "a rule's except is not a pattern or a list of patterns", false)?,
    };
    let protocols = match fields.get("protocols") {
        None => Vec::new(),
        Some(value) => {
            let names = strings(value, "a rule's protocols is not a list of protocol names", false)?;
            if names.iter().any(|n| !PROTOCOLS.contains(&n.as_str())) {
                return Err(ClaimsError::Permissions("a rule names an unknown protocol"));
            }
            names
        }
    };
    Ok(Permission { action, paths, except, protocols })
}

/// The array of rules in the first present claim of `keys`: a JSON array, or
/// the text of one (what a Keycloak mapper produces).
fn permissions(object: &Map<String, Value>, keys: &[String]) -> Result<Vec<Permission>, ClaimsError> {
    let Some(raw) = keys.iter().find_map(|key| object.get(key)) else {
        return Err(ClaimsError::PermissionsMissing(keys.first().cloned().unwrap_or_default()));
    };
    let parsed;
    let list = match raw {
        Value::Array(items) => items,
        Value::String(text) => {
            parsed =
                json::parse(text.as_bytes()).map_err(|_| ClaimsError::Permissions("the claim's text is not JSON"))?;
            match &parsed {
                Value::Array(items) => items,
                _ => return Err(ClaimsError::Permissions("the claim's text is not an array")),
            }
        }
        _ => return Err(ClaimsError::Permissions("the claim is not an array")),
    };
    if list.len() > MAX_PERMISSIONS {
        return Err(ClaimsError::Permissions("too many rules"));
    }
    list.iter().map(permission).collect()
}

fn networks(object: &Map<String, Value>) -> Result<Vec<String>, ClaimsError> {
    let Some(raw) = object.get(IPS_CLAIM) else { return Ok(Vec::new()) };
    let list = strings(raw, "oxrtc_ips is not an address or a list of addresses", false)?;
    for entry in &list {
        let (address, prefix) = entry.split_once('/').map_or((entry.as_str(), None), |(a, p)| (a, Some(p)));
        let ip: IpAddr =
            address.parse().map_err(|_| ClaimsError::Permissions("oxrtc_ips holds an entry that is not an address"))?;
        if let Some(prefix) = prefix {
            let largest = if ip.is_ipv4() { 32 } else { 128 };
            let digits = !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit());
            if !digits || prefix.parse::<u8>().map_or(true, |n| n > largest) {
                return Err(ClaimsError::Permissions("oxrtc_ips holds a prefix out of range"));
            }
        }
    }
    Ok(list)
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
