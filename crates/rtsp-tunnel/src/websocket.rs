//! The WebSocket upgrade of both sides (RFC 6455 section 4), for RTSP.
//!
//! Measured on the reference binaries (`docs/DECISIONS.md`, D82):
//!
//! * MediaMTX 1.21.3 upgrades on its RTSP port only a request offering exactly
//!   `Sec-WebSocket-Protocol: rtsp.onvif.org` (none, `binary` or a list: 400),
//!   and answers `101` with no `Sec-WebSocket-Protocol`;
//! * its client sends `GET /` with that protocol;
//! * go2rtc 1.9.15's client offers `binary` ("important for Axis cameras") and
//!   checks only the status and `Sec-WebSocket-Accept`, so it cannot pull from
//!   MediaMTX this way.
//!
//! The server side here accepts either name, a list holding one, and a request
//! offering none, and names the one it took. A request offering only other
//! protocols is not RTSP and is refused.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha1::{Digest as _, Sha1};

use crate::head::{Head, Start, writable};

/// The subprotocol the ONVIF streaming specification names.
pub const PROTOCOL_ONVIF: &str = "rtsp.onvif.org";

/// The subprotocol go2rtc's client and Axis cameras use.
pub const PROTOCOL_BINARY: &str = "binary";

/// The identifier `Sec-WebSocket-Accept` is computed with (section 1.3).
const GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// Why an upgrade fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UpgradeError {
    /// Not a `GET` of HTTP/1.1 asking to upgrade its connection.
    #[error("not a WebSocket upgrade request")]
    Request,
    /// `Sec-WebSocket-Version` is not 13: answer `426`.
    #[error("only WebSocket version 13 is spoken")]
    Version,
    /// `Sec-WebSocket-Key` is missing or not 16 bytes of base64.
    #[error("a missing or malformed Sec-WebSocket-Key")]
    Key,
    /// Protocols were offered, none of them RTSP's.
    #[error("no RTSP subprotocol among those offered")]
    Protocol,
    /// The server did not answer `101`.
    #[error("the server answered {0} to the WebSocket upgrade")]
    Status(u16),
    /// The server's `Sec-WebSocket-Accept` does not follow from the key sent.
    #[error("the server's Sec-WebSocket-Accept is wrong")]
    Accept,
    /// A value to be written holds a control character.
    #[error("a control character in a value of the upgrade request")]
    Value,
}

/// `Sec-WebSocket-Key` from 16 random bytes the caller draws.
pub fn key(nonce: [u8; 16]) -> String {
    STANDARD.encode(nonce)
}

/// `Sec-WebSocket-Accept` of a key (section 4.2.2).
pub fn accept(key: &str) -> String {
    let mut sha = Sha1::new();
    sha.update(key.as_bytes());
    sha.update(GUID);
    STANDARD.encode(sha.finalize())
}

/// A client's upgrade request.
#[derive(Debug, Clone, Copy)]
pub struct ClientRequest<'a> {
    /// The `Host` header.
    pub host: &'a str,
    /// The request target (path and query).
    pub target: &'a str,
    /// The `Sec-WebSocket-Key`, from [`key`].
    pub key: &'a str,
    /// The subprotocol offered.
    pub protocol: &'a str,
    /// The `Authorization` header of the WebSocket itself (not RTSP's).
    pub authorization: Option<&'a str>,
    /// The `User-Agent`.
    pub user_agent: &'a str,
}

impl ClientRequest<'_> {
    /// The bytes to send.
    ///
    /// # Errors
    ///
    /// [`UpgradeError::Value`] when a value would break out of its line.
    pub fn write(&self) -> Result<Vec<u8>, UpgradeError> {
        let values =
            [self.host, self.target, self.key, self.protocol, self.authorization.unwrap_or(""), self.user_agent];
        if !values.into_iter().all(writable) || self.target.contains([' ', '\t']) {
            return Err(UpgradeError::Value);
        }
        let mut out = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Protocol: {}\r\n",
            self.target, self.host, self.user_agent, self.key, self.protocol
        );
        if let Some(authorization) = self.authorization {
            out.push_str("Authorization: ");
            out.push_str(authorization);
            out.push_str("\r\n");
        }
        out.push_str("\r\n");
        Ok(out.into_bytes())
    }
}

/// Checks a server's answer to the request that carried `key`.
///
/// As lenient as go2rtc on purpose: the status and the accept value decide;
/// `Upgrade`, `Connection` and the subprotocol's echo are not required, since
/// MediaMTX echoes none and some cameras are sloppy.
///
/// # Errors
///
/// [`UpgradeError::Status`] and [`UpgradeError::Accept`].
pub fn check_response(head: &Head, key: &str) -> Result<(), UpgradeError> {
    let Start::Response { status, .. } = head.start else { return Err(UpgradeError::Request) };
    if status != 101 {
        return Err(UpgradeError::Status(status));
    }
    if head.header("Sec-WebSocket-Accept") != Some(accept(key).as_str()) {
        return Err(UpgradeError::Accept);
    }
    Ok(())
}

/// What a server learns from a client's upgrade request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upgrade {
    /// The request target.
    pub target: String,
    /// The accept value to answer with.
    pub accept: String,
    /// The subprotocol taken, if one was offered.
    pub protocol: Option<&'static str>,
    /// The `Origin` header: a browser sent this request.
    pub origin: Option<String>,
}

/// Whether a request asks to become a WebSocket.
pub fn is_upgrade(head: &Head) -> bool {
    head.has_token("Upgrade", "websocket")
}

/// Reads a client's upgrade request. The caller decides on `origin` (a page in
/// a browser must not drive an RTSP server unless its origin is allowed).
///
/// # Errors
///
/// [`UpgradeError`] saying what to refuse it for.
pub fn read_upgrade(head: &Head) -> Result<Upgrade, UpgradeError> {
    let Start::Request { method, target, http_1_0 } = &head.start else { return Err(UpgradeError::Request) };
    if method != "GET" || *http_1_0 || !is_upgrade(head) || !head.has_token("Connection", "upgrade") {
        return Err(UpgradeError::Request);
    }
    if head.header("Sec-WebSocket-Version") != Some("13") {
        return Err(UpgradeError::Version);
    }
    let mut keys = head.all("Sec-WebSocket-Key");
    let (Some(key), None) = (keys.next(), keys.next()) else { return Err(UpgradeError::Key) };
    if STANDARD.decode(key).map_or(true, |nonce| nonce.len() != 16) {
        return Err(UpgradeError::Key);
    }
    let offered = |name| head.tokens("Sec-WebSocket-Protocol").any(|t| t == name);
    let protocol = [PROTOCOL_ONVIF, PROTOCOL_BINARY].into_iter().find(|&name| offered(name));
    if protocol.is_none() && head.tokens("Sec-WebSocket-Protocol").next().is_some() {
        return Err(UpgradeError::Protocol);
    }
    Ok(Upgrade {
        target: target.clone(),
        accept: accept(key),
        protocol,
        origin: head.header("Origin").map(str::to_owned),
    })
}

/// The server's `101`.
pub fn response(upgrade: &Upgrade) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {}\r\n",
        upgrade.accept
    );
    if let Some(protocol) = upgrade.protocol {
        out.push_str("Sec-WebSocket-Protocol: ");
        out.push_str(protocol);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out.into_bytes()
}

#[cfg(test)]
#[path = "websocket_tests.rs"]
mod tests;
