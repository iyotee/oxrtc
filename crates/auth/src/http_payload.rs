//! The question the backend is asked (F20X4): MediaMTX's ten keys, built from
//! an [`AuthRequest`] the way MediaMTX 1.21.3 builds them from its own.

use oxrtc_core::auth::{Action, AuthRequest, Credentials};
use serde::Serialize;

/// The JSON document posted to the backend.
#[derive(Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Payload<'a> {
    pub ip: String,
    pub user: String,
    pub password: String,
    pub token: String,
    pub action: &'static str,
    pub path: &'a str,
    pub protocol: &'static str,
    pub id: Option<&'a str>,
    pub query: &'a str,
    pub user_agent: &'a str,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub extended: Option<Extended<'a>>,
}

/// What `auth.http.extended: true` adds.
#[derive(Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Extended<'a> {
    /// The protocol of the listener that took the request, `http` for the
    /// control actions too (whose `protocol` is empty, as MediaMTX's).
    pub listener: &'static str,
    pub secure: bool,
    pub host: Option<&'a str>,
    pub forwarded_for: Option<&'a str>,
}

/// A credential a backend cannot judge, so it is never asked: saying only the
/// user name would let a backend that knows the name allow it with no proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unsendable(pub &'static str);

/// The payload for `request`.
pub(crate) fn of<'a>(request: &AuthRequest<'a>, extended: bool) -> Result<Payload<'a>, Unsendable> {
    let (mut user, mut password, mut token) = (String::new(), String::new(), String::new());
    match &request.credentials {
        Credentials::None => {}
        Credentials::Password { user: name, pass } => {
            user.clone_from(name);
            password.clone_from(pass);
            token.clone_from(pass);
        }
        // MediaMTX reads `Bearer a:b` as a user and a password (OBS has no
        // other field), anything else as a token.
        Credentials::Token(text) => match text.split_once(':') {
            Some((name, pass)) if !pass.contains(':') => {
                name.clone_into(&mut user);
                pass.clone_into(&mut password);
                pass.clone_into(&mut token);
            }
            _ => token.clone_from(text),
        },
        Credentials::Digest(_) => return Err(Unsendable("a Digest response cannot be checked by a backend")),
        Credentials::ProxyUser(_) => return Err(Unsendable("a proxy's user is not a credential a backend can check")),
    }
    // RTSP and RTMP players have nowhere else to put a token; MediaMTX reads
    // the query of no other protocol unless a deprecated key says so.
    if token.is_empty() && matches!(request.protocol.as_str(), "rtsp" | "rtmp") {
        token = query_token(request.query).unwrap_or_default();
    }
    let control = matches!(request.action, Action::Api | Action::Metrics | Action::Pprof | Action::Config);
    let extended = extended.then(|| Extended {
        listener: request.protocol.as_str(),
        secure: request.secure,
        host: request.host,
        forwarded_for: request.forwarded_for,
    });
    Ok(Payload {
        ip: request.ip.to_canonical().to_string(),
        user,
        password,
        token,
        action: request.action.as_str(),
        path: request.path,
        protocol: if control { "" } else { request.protocol.as_str() },
        id: request.session,
        query: request.query,
        user_agent: request.user_agent,
        extended,
    })
}

/// The decoded pairs of a query string; `None` for one Go's `url.ParseQuery`
/// refuses (a `;`, a broken escape), of which MediaMTX reads nothing.
pub(crate) fn query_pairs(query: &str) -> Option<Vec<(String, String)>> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            if pair.contains(';') {
                return None;
            }
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((unescape(key)?, unescape(value)?))
        })
        .collect()
}

/// `token=`, else the legacy `jwt=`, each only when given exactly once.
fn query_token(query: &str) -> Option<String> {
    let pairs = query_pairs(query)?;
    ["token", "jwt"].into_iter().find_map(|wanted| {
        let mut found = pairs.iter().filter(|(key, _)| key == wanted);
        match (found.next(), found.next()) {
            (Some((_, value)), None) => Some(value.clone()),
            _ => None,
        }
    })
}

fn unescape(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'+' => out.push(b' '),
            b'%' => {
                let high = char::from(bytes.next()?).to_digit(16)?;
                let low = char::from(bytes.next()?).to_digit(16)?;
                out.push(u8::try_from(high << 4 | low).ok()?);
            }
            _ => out.push(byte),
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
#[path = "http_payload_tests.rs"]
mod tests;
