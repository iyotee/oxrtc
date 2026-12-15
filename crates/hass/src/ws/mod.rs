//! The WebSocket client of Home Assistant: its framing ([`conn`]), the command
//! multiplexer on one connection ([`mux`]) and the login that joins them
//! ([`connect`]).

use oxrtc_core::Secret;
use oxrtc_net::Tls;
use oxrtc_net::ws::{self, WsMessage, WsOptions};

use crate::error::HassError;
use crate::settings::Settings;

pub mod conn;
pub mod mux;

pub use mux::{Answer, Client, MuxLimits, Subscription};

/// Where an instance's WebSocket API is, for a base URL (`http://host:8123`,
/// `https://host/prefix`): the scheme turned into `ws`/`wss` and `/api/websocket` added.
pub fn websocket_url(base: &str) -> Result<String, HassError> {
    Ok(format!("{}/api/websocket", socket_base(base)?))
}

/// Where the Supervisor's proxy to Home Assistant's WebSocket is, for the
/// Supervisor's address (`http://supervisor`): `ws://supervisor/core/websocket`.
pub fn supervisor_websocket_url(base: &str) -> Result<String, HassError> {
    Ok(format!("{}/core/websocket", socket_base(base)?))
}

/// `base` with its scheme turned into `ws`/`wss`, and no trailing slash.
fn socket_base(base: &str) -> Result<String, HassError> {
    let trimmed = base.trim().trim_end_matches('/');
    let rest = if let Some(rest) = strip(trimmed, "https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = strip(trimmed, "http://") {
        format!("ws://{rest}")
    } else if strip(trimmed, "wss://").is_some() || strip(trimmed, "ws://").is_some() {
        trimmed.to_owned()
    } else {
        return Err(HassError::Unsupported("hass.url must start with http:// or https://".to_owned()));
    };
    Ok(rest)
}

fn strip<'a>(text: &'a str, scheme: &str) -> Option<&'a str> {
    let head = text.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme).then(|| &text[scheme.len()..])
}

/// Opens `url` (a `ws://` or `wss://` address of `/api/websocket`), logs in
/// with `token` and starts the multiplexer. The connect, the TLS handshake,
/// the upgrade and the login share `settings.connect_timeout`. A
/// `auth_invalid` is [`HassError::AuthInvalid`] and is never retried here:
/// Home Assistant counts wrong logins per address and bans it.
pub async fn connect(
    url: &str,
    token: &Secret,
    verify: bool,
    settings: &Settings,
    tls: &Tls,
) -> Result<Client, HassError> {
    let options = WsOptions {
        connect_timeout: settings.connect_timeout,
        max_message: settings.max_message,
        verify,
        headers: Vec::new(),
    };
    let budget = settings.connect_timeout;
    let login = async {
        let mut socket = ws::connect(url, &options, tls).await?;
        match next_text(&mut socket).await? {
            conn::Frame::AuthRequired => {}
            _ => return Err(HassError::Protocol("Home Assistant did not ask for authentication first".to_owned())),
        }
        socket.send_text(conn::auth_message(token)).await?;
        match next_text(&mut socket).await? {
            conn::Frame::AuthOk { version } => Ok((socket, version)),
            conn::Frame::AuthInvalid { .. } => Err(HassError::AuthInvalid),
            _ => Err(HassError::Protocol("an unexpected answer to the login".to_owned())),
        }
    };
    let (socket, version) = match tokio::time::timeout(budget, login).await {
        Ok(result) => result?,
        Err(_) => return Err(HassError::Unreachable(format!("the login took over {} s", budget.as_secs().max(1)))),
    };
    let limits = MuxLimits {
        command_timeout: settings.command_timeout,
        ping_every: settings.ping_every,
        pong_within: settings.pong_within,
    };
    Ok(Client::start(socket, limits, version))
}

/// A close of the connection, as the code of its close frame tells: 1001
/// (going away), 1012 (service restart) and 1013 (try again later) are Home
/// Assistant stopping or restarting, which takes a minute or two and is
/// asked again on the backoff, not at once.
pub(crate) fn closed(socket: &ws::WebSocket, what: &str) -> HassError {
    match socket.close_code() {
        Some(1001 | 1012 | 1013) => HassError::Busy("Home Assistant is stopping or restarting".to_owned()),
        _ => HassError::Closed(what.to_owned()),
    }
}

async fn next_text(socket: &mut ws::WebSocket) -> Result<conn::Frame, HassError> {
    match socket.recv().await? {
        Some(WsMessage::Text(text)) => {
            let mut frames = conn::parse_frames(&text)?;
            if frames.len() != 1 {
                return Err(HassError::Protocol("a batch during the login".to_owned()));
            }
            Ok(frames.remove(0))
        }
        Some(WsMessage::Binary(_)) => Err(HassError::Protocol("a binary message during the login".to_owned())),
        None => Err(closed(socket, "Home Assistant closed the connection during the login")),
    }
}
