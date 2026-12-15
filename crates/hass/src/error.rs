//! What can go wrong talking to Home Assistant, and which `SourceError` class
//! each failure becomes. The class matters: the hub backs `Auth` off slowly
//! (Home Assistant bans an address after wrong logins when `http:
//! ip_ban_enabled` is set - `components/websocket_api/auth.py` and
//! `components/http/ban.py` of 2026.11.3), retries `Unreachable` and `Busy` on
//! its cadence, and gives a `Declined` a slower one.
//!
//! No message here carries a token, a URL or a header value.

use oxrtc_core::SourceError;
use oxrtc_net::ws::WsError;

/// A failure of the Home Assistant client.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HassError {
    /// Home Assistant answered `auth_invalid` (or its address is banned).
    #[error("authentication refused by Home Assistant")]
    AuthInvalid,
    /// No connection could be made, or it dropped.
    #[error("unreachable: {0}")]
    Unreachable(String),
    /// Home Assistant is up and asks to be asked later (starting, rationing).
    #[error("busy: {0}")]
    Busy(String),
    /// A command did not get its answer in time.
    #[error("no answer to a command within {0} ms")]
    Timeout(u64),
    /// The connection ended (closed in order, lost pong, our own close).
    #[error("the connection to Home Assistant ended: {0}")]
    Closed(String),
    /// Home Assistant said the entity or the command does not exist.
    #[error("not found: {0}")]
    NotFound(String),
    /// A command failed with an error code of Home Assistant's.
    #[error("Home Assistant refused the command ({code}): {message}")]
    Command {
        /// Home Assistant's error code (`unknown_error`, `home_assistant_error`...).
        code: String,
        /// Its message, cut to [`MAX_MESSAGE_CHARS`].
        message: String,
    },
    /// The certificate Home Assistant presented was not accepted; the text says
    /// why and what to do about it.
    #[error("certificate: {0}")]
    Certificate(String),
    /// The token could not be had: its file is missing, empty or not a file.
    #[error("{0}")]
    Token(String),
    /// What Home Assistant sent breaks its own protocol.
    #[error("protocol: {0}")]
    Protocol(String),
    /// A bound of this client was reached (pending commands, subscriptions, connections).
    #[error("limit: {0}")]
    Limit(String),
    /// A message over the cap.
    #[error("a message from Home Assistant exceeded {0} bytes")]
    TooLarge(usize),
    /// The configuration or the spec asks for something this build does not do.
    #[error("unsupported: {0}")]
    Unsupported(String),
}

/// The longest error message of Home Assistant that is kept.
pub const MAX_MESSAGE_CHARS: usize = 200;

/// Cuts `text` to [`MAX_MESSAGE_CHARS`] characters and drops control characters:
/// what Home Assistant says is shown to an operator, never trusted.
pub fn tidy(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_MESSAGE_CHARS).collect()
}

impl From<WsError> for HassError {
    fn from(error: WsError) -> Self {
        match error {
            // 401: wrong or missing credentials; 403: the address is banned after wrong logins.
            WsError::Status(401 | 403) => Self::AuthInvalid,
            // Starting up, or asking to be asked less often.
            WsError::Status(code @ (429 | 500..=599)) => Self::Busy(format!("HTTP {code} from Home Assistant")),
            WsError::Status(404) => Self::NotFound("the WebSocket API is not at this address".to_owned()),
            WsError::Status(code @ 300..=399) => Self::Unsupported(format!(
                "Home Assistant answered a redirect (HTTP {code}): set hass.url to the final address"
            )),
            WsError::Status(code) => Self::Protocol(format!("the upgrade was answered with HTTP {code}")),
            WsError::TooLarge(max) => Self::TooLarge(max),
            WsError::Url(why) => Self::Unsupported(why),
            WsError::Protocol(why) => Self::Protocol(why),
            WsError::Connect(why) => Self::Unreachable(why),
            WsError::Tls(why) => certificate(&why).map_or_else(|| Self::Unreachable(why), Self::Certificate),
            WsError::Timeout(secs) => Self::Unreachable(format!("connecting took over {secs} s")),
            WsError::Handshake(why) | WsError::Io(why) => Self::Unreachable(why),
        }
    }
}

/// What a rejected certificate means for the operator, from rustls' own words
/// (`TLS: invalid peer certificate: UnknownIssuer`); `None` when the failure is
/// not about the certificate (a plain-HTTP port, a reset, no roots).
fn certificate(why: &str) -> Option<String> {
    // rustls spells a cause two ways: its variant (`UnknownIssuer`) or a sentence
    // (`certificate not valid for name ...`, `certificate expired: ...`), by version.
    let cause = why.split("invalid peer certificate: ").nth(1)?.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| cause.contains(w));
    let text = if has(&["unknownissuer", "unknown issuer"]) {
        "its issuer is not trusted (hass.ca_file trusts a private authority; #insecure or hass.verify: false skips the check)"
    } else if has(&["notvalidforname", "not valid for name"]) {
        "it is not valid for the host name used (use the name on the certificate in hass.url)"
    } else if has(&["notvalidyet", "not valid yet", "not yet valid"]) {
        "it is not valid yet (check this machine's clock)"
    } else if has(&["expired"]) {
        "it has expired"
    } else if has(&["revoked"]) {
        "it has been revoked"
    } else if has(&["badsignature", "unsupportedsignature", "signature"]) {
        "its signature cannot be checked (#insecure or hass.verify: false skips the check)"
    } else {
        "it was refused"
    };
    Some(format!("Home Assistant's certificate was not accepted: {text}"))
}

impl From<HassError> for SourceError {
    fn from(error: HassError) -> Self {
        let text = error.to_string();
        match error {
            HassError::AuthInvalid => Self::Auth,
            HassError::Unreachable(_) | HassError::Closed(_) | HassError::Timeout(_) | HassError::Certificate(_) => {
                Self::Unreachable(text)
            }
            HassError::Token(_) => Self::Declined(text),
            HassError::Busy(_) | HassError::Limit(_) => Self::Busy(text),
            HassError::NotFound(_) => Self::Declined(text),
            HassError::Command { .. } => Self::Declined(text),
            HassError::Protocol(_) | HassError::TooLarge(_) => Self::Protocol(text),
            HassError::Unsupported(_) => Self::Unsupported(text),
        }
    }
}

#[cfg(test)]
#[path = "error_tests.rs"]
mod tests;
