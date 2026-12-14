//! `#ice_servers=<json>`: the ICE servers one pulled source brings, in the
//! JSON go2rtc's Kinesis and OpenIPC sources read (the shape of a browser's
//! `RTCIceServer`): `[{"urls":["stun:host:3478"]},{"urls":"turn:host",
//! "username":"u","credential":"c"}]`, or one object alone.
//!
//! Nothing here is trusted: a source arrives through the API. The list, the
//! URLs and the credentials are bounded, and an error names what is wrong
//! without quoting the value (a TURN credential is one).

use oxrtc_core::{IceServer, Secret, SpecError};
use serde_json::Value;

/// Most servers one source may bring.
pub const MAX_ICE_SERVERS: usize = 8;
/// Most URLs one server may name.
pub const MAX_ICE_URLS: usize = 4;
/// Longest ICE server URL, in bytes.
pub const MAX_ICE_URL_BYTES: usize = 256;
/// Longest TURN user name, in bytes.
pub const MAX_ICE_USERNAME_BYTES: usize = 256;
/// Longest TURN credential, in bytes.
pub const MAX_ICE_CREDENTIAL_BYTES: usize = 512;

fn invalid(reason: impl Into<String>) -> SpecError {
    SpecError::Invalid(reason.into())
}

const SCHEMES: [&str; 4] = ["stun:", "stuns:", "turn:", "turns:"];

fn url_of(value: &Value) -> Result<String, SpecError> {
    let Some(url) = value.as_str() else {
        return Err(invalid("#ice_servers: a URL is a string"));
    };
    let scheme_ok = SCHEMES.iter().any(|scheme| {
        url.get(..scheme.len()).is_some_and(|head| head.eq_ignore_ascii_case(scheme)) && url.len() > scheme.len()
    });
    if !scheme_ok || url.len() > MAX_ICE_URL_BYTES || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(invalid(format!(
            "#ice_servers: a URL is stun:, stuns:, turn: or turns: and a host, at most {MAX_ICE_URL_BYTES} bytes"
        )));
    }
    Ok(url.to_owned())
}

fn text_of(object: &serde_json::Map<String, Value>, key: &str, bound: usize) -> Result<Option<String>, SpecError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.len() <= bound && !text.chars().any(char::is_control) => {
            Ok(Some(text.clone()))
        }
        Some(_) => Err(invalid(format!("#ice_servers: {key} is a string of at most {bound} bytes"))),
    }
}

fn server_of(value: &Value) -> Result<IceServer, SpecError> {
    let Some(object) = value.as_object() else {
        return Err(invalid("#ice_servers: each server is an object {\"urls\": ...}"));
    };
    let urls = match object.get("urls").or_else(|| object.get("url")) {
        Some(single @ Value::String(_)) => vec![url_of(single)?],
        Some(Value::Array(list)) if !list.is_empty() && list.len() <= MAX_ICE_URLS => {
            list.iter().map(url_of).collect::<Result<Vec<_>, _>>()?
        }
        _ => return Err(invalid(format!("#ice_servers: urls is a URL or a list of 1 to {MAX_ICE_URLS}"))),
    };
    let mut server = IceServer::new(urls);
    let username = text_of(object, "username", MAX_ICE_USERNAME_BYTES)?;
    let credential = text_of(object, "credential", MAX_ICE_CREDENTIAL_BYTES)?;
    if let (Some(username), Some(credential)) = (&username, &credential) {
        server = server.with_credential(username.clone(), Secret::new(credential.clone()));
    } else if username.is_some() || credential.is_some() {
        return Err(invalid("#ice_servers: a server's username and credential come together"));
    }
    Ok(server)
}

/// The servers a `#ice_servers=` value names: a JSON array of objects, or one
/// object.
pub fn parse_ice_servers(text: &str) -> Result<Vec<IceServer>, SpecError> {
    if text.len() > 4096 {
        return Err(invalid("#ice_servers is at most 4096 bytes"));
    }
    let value: Value =
        serde_json::from_str(text).map_err(|_| invalid("#ice_servers is JSON: [{\"urls\":[\"stun:host:3478\"]}]"))?;
    let servers = match &value {
        Value::Array(list) if list.len() <= MAX_ICE_SERVERS => list.iter().map(server_of).collect(),
        Value::Array(_) => Err(invalid(format!("#ice_servers names at most {MAX_ICE_SERVERS} servers"))),
        Value::Object(_) => server_of(&value).map(|server| vec![server]),
        _ => Err(invalid("#ice_servers is a JSON array of servers or one server")),
    }?;
    if servers.is_empty() {
        return Err(invalid("#ice_servers names no server"));
    }
    Ok(servers)
}

#[cfg(test)]
#[path = "ice_tests.rs"]
mod tests;
