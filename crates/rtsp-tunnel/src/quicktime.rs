//! Apple's QuickTime tunnel: RTSP over two HTTP requests that share an
//! `x-sessioncookie`.
//!
//! * The **`GET`** is answered `200` with `application/x-rtsp-tunnelled` and
//!   its connection then carries the server's RTSP bytes as they are,
//!   interleaved RTP included.
//! * The **`POST`**, usually on a second connection, carries the client's bytes
//!   in base64 ([`crate::base64_stream`]); its `Content-Length` is a fiction
//!   (FFmpeg 8.0.1 says 32767, gortsplib 30000) and is not read.
//!
//! The headers written are those the reference binaries were captured writing:
//! the client's as FFmpeg's, the server's answer byte for byte MediaMTX
//! 1.21.3's.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::head::{Head, Start, writable};

/// The tunnel's media type.
pub const MIME: &str = "application/x-rtsp-tunnelled";

/// The most characters of a session cookie. FFmpeg sends 16, gortsplib 32.
pub const MAX_COOKIE: usize = 128;

/// The `Content-Length` a client announces for its endless `POST`.
const POST_LENGTH: u16 = 32767;

/// Why a tunnel request or answer fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum QuickTimeError {
    /// Neither a `GET` nor a `POST`.
    #[error("an HTTP tunnel is a GET and a POST")]
    Method,
    /// A cookie that is empty, over [`MAX_COOKIE`] characters, repeated, or
    /// not visible ASCII.
    #[error("a malformed x-sessioncookie")]
    Cookie,
    /// The server did not answer `200`.
    #[error("the server answered {0} to the HTTP tunnel")]
    Status(u16),
    /// A value to be written holds a control character.
    #[error("a control character in a value of the tunnel request")]
    Value,
}

/// The half of a tunnel a request opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Half {
    /// The server's bytes go down this connection.
    Get,
    /// The client's bytes come up this one.
    Post,
}

/// A tunnel request, as a server reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelRequest {
    /// Which half it opens.
    pub half: Half,
    /// What joins the two halves.
    pub cookie: String,
    /// The request target.
    pub target: String,
    /// `true` for HTTP/1.0: the answer is then HTTP/1.0 too, as MediaMTX's.
    pub http_1_0: bool,
    /// The `Origin` header: a browser sent this request.
    pub origin: Option<String>,
}

/// Whether a request belongs to a tunnel.
pub fn is_tunnel(head: &Head) -> bool {
    head.header("x-sessioncookie").is_some()
}

/// Reads a tunnel request. `Accept` and `Content-Type` are not required: the
/// cookie header, which a browser cannot send across origins without asking
/// first, is what makes a request a tunnel's.
///
/// # Errors
///
/// [`QuickTimeError::Method`] and [`QuickTimeError::Cookie`].
pub fn read_request(head: &Head) -> Result<TunnelRequest, QuickTimeError> {
    let Start::Request { method, target, http_1_0 } = &head.start else { return Err(QuickTimeError::Method) };
    let half = match method.as_str() {
        "GET" => Half::Get,
        "POST" => Half::Post,
        _ => return Err(QuickTimeError::Method),
    };
    let mut cookies = head.all("x-sessioncookie");
    let (Some(cookie), None) = (cookies.next(), cookies.next()) else { return Err(QuickTimeError::Cookie) };
    if cookie.is_empty() || cookie.len() > MAX_COOKIE || !cookie.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(QuickTimeError::Cookie);
    }
    Ok(TunnelRequest {
        half,
        cookie: cookie.to_owned(),
        target: target.clone(),
        http_1_0: *http_1_0,
        origin: head.header("Origin").map(str::to_owned),
    })
}

/// The server's answer to either half.
pub fn response(http_1_0: bool) -> Vec<u8> {
    let version = if http_1_0 { "1.0" } else { "1.1" };
    format!(
        "HTTP/{version} 200 OK\r\nCache-Control: no-cache\r\nConnection: close\r\nContent-Type: {MIME}\r\n\
         Pragma: no-cache\r\n\r\n"
    )
    .into_bytes()
}

/// A session cookie from 16 random bytes the caller draws: 32 hex digits.
pub fn cookie(nonce: [u8; 16]) -> String {
    format!("{:032x}", u128::from_be_bytes(nonce))
}

/// A client's two requests.
#[derive(Debug, Clone, Copy)]
pub struct ClientTunnel<'a> {
    /// The `Host` header.
    pub host: &'a str,
    /// The request target (path and query), the same on both halves.
    pub target: &'a str,
    /// The cookie joining them, from [`cookie`].
    pub cookie: &'a str,
    /// The `Authorization` header, for a proxy or server that asks on HTTP.
    pub authorization: Option<&'a str>,
    /// The `User-Agent`.
    pub user_agent: &'a str,
}

impl ClientTunnel<'_> {
    /// The head of one half.
    ///
    /// # Errors
    ///
    /// [`QuickTimeError::Value`] when a value would break out of its line.
    pub fn request(&self, half: Half) -> Result<Vec<u8>, QuickTimeError> {
        let values = [self.host, self.target, self.cookie, self.authorization.unwrap_or(""), self.user_agent];
        if !values.into_iter().all(writable) || self.target.contains([' ', '\t']) {
            return Err(QuickTimeError::Value);
        }
        let method = match half {
            Half::Get => "GET",
            Half::Post => "POST",
        };
        let mut out = format!(
            "{method} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nx-sessioncookie: {}\r\n\
             Pragma: no-cache\r\nCache-Control: no-cache\r\n",
            self.target, self.host, self.user_agent, self.cookie
        );
        match half {
            Half::Get => out.push_str(&format!("Accept: {MIME}\r\n")),
            Half::Post => out.push_str(&format!(
                "Content-Type: {MIME}\r\nContent-Length: {POST_LENGTH}\r\nExpires: Sun, 9 Jan 1972 00:00:00 GMT\r\n"
            )),
        }
        if let Some(authorization) = self.authorization {
            out.push_str(&format!("Authorization: {authorization}\r\n"));
        }
        out.push_str("\r\n");
        Ok(out.into_bytes())
    }
}

/// Checks the server's answer to the `GET`.
///
/// # Errors
///
/// [`QuickTimeError::Status`] for anything but `200`.
pub fn check_response(head: &Head) -> Result<(), QuickTimeError> {
    match head.start {
        Start::Response { status: 200, .. } => Ok(()),
        Start::Response { status, .. } => Err(QuickTimeError::Status(status)),
        Start::Request { .. } => Err(QuickTimeError::Method),
    }
}

/// Appends one write of the client to the `POST`'s body: encoded on its own,
/// padding included, as FFmpeg and gortsplib do.
pub fn write_body(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(STANDARD.encode(bytes).as_bytes());
}

#[cfg(test)]
#[path = "quicktime_tests.rs"]
mod tests;
