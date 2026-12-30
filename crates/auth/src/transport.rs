//! What the engine asks of the network, as a trait (F20X3, F20X4).
//!
//! This crate opens no socket (`lib.rs`): the two methods that must talk to
//! another server, a JWKS (`jwt::keyset`) and the HTTP backend, are written
//! against [`HttpTransport`], and the binary implements it with the bounded
//! one-shot client of `oxrtc-http-client` (F20X1). A test implements it with a
//! script, so every rule of the callers is proven without a clock or a server,
//! and `tests/jwks_socket.rs` implements it over a real socket.
//!
//! What an implementation owes its callers: the request goes to the URL it is
//! given and to no other origin (a redirect is followed only within the origin,
//! or from `http` to `https`, at most three times), the head and the body are
//! bounded, `timeout` covers the whole call, and an error never quotes the URL
//! (a query may carry a secret) or the peer's text.

use std::fmt;
use std::time::Duration;

use futures_util::future::BoxFuture;

/// The SHA-256 digest of a server's certificate, which a source may pin
/// (`jwks_fingerprint`, `http.fingerprint`; MediaMTX's `authJWTJWKSFingerprint`
/// and `authHTTPFingerprint`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Pin(pub [u8; 32]);

impl fmt::Debug for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pin(sha256)")
    }
}

/// Why a fingerprint was refused. Never quotes the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PinError {
    /// Not 64 hexadecimal digits (colons between bytes are allowed).
    #[error("a fingerprint is the SHA-256 of the certificate: 64 hexadecimal digits, colons allowed")]
    Malformed,
}

impl Pin {
    /// Reads a fingerprint as MediaMTX does: hexadecimal, either case, with or
    /// without the colons `openssl x509 -fingerprint` prints, with an optional
    /// `sha256:` prefix (oxrtc's own spelling for sources).
    pub fn parse(text: &str) -> Result<Self, PinError> {
        let text = text.trim();
        let text = text.strip_prefix("sha256:").or_else(|| text.strip_prefix("SHA256:")).unwrap_or(text);
        let mut out = [0u8; 32];
        let mut digits = text.bytes().filter(|&byte| byte != b':');
        for slot in &mut out {
            let high = digits.next().and_then(nibble).ok_or(PinError::Malformed)?;
            let low = digits.next().and_then(nibble).ok_or(PinError::Malformed)?;
            *slot = high << 4 | low;
        }
        if digits.next().is_some() {
            return Err(PinError::Malformed);
        }
        Ok(Self(out))
    }
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// A GET.
#[derive(Debug, Clone)]
pub struct HttpGet {
    /// An `http` or `https` URL from the configuration, never from a request.
    pub url: String,
    /// The most time the whole call may take.
    pub timeout: Duration,
    /// The most body bytes read: a longer body is [`TransportError::TooLarge`].
    pub max_body: usize,
    /// The certificate this server must hold, when pinned.
    pub pin: Option<Pin>,
    /// The `ETag` of the copy already held, sent as `If-None-Match`.
    pub if_none_match: Option<String>,
}

/// A `POST` of a JSON document (the HTTP backend's question).
#[derive(Clone)]
pub struct HttpPost {
    /// An `http` or `https` URL from the configuration, never from a request.
    pub url: String,
    /// The most time the whole call may take.
    pub timeout: Duration,
    /// The most body bytes read: a longer body with a 2xx status is
    /// [`TransportError::TooLarge`], with another status it is cut.
    pub max_body: usize,
    /// The certificate this server must hold, when pinned.
    pub pin: Option<Pin>,
    /// Headers besides `Host`, `Content-Type`, `Content-Length` and
    /// `User-Agent`. Their values are secrets.
    pub headers: Vec<(String, String)>,
    /// The `application/json` body. It holds the client's password.
    pub body: Vec<u8>,
}

impl fmt::Debug for HttpPost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // the URL, the headers and the body all carry secrets
        f.debug_struct("HttpPost")
            .field("timeout", &self.timeout)
            .field("body_bytes", &self.body.len())
            .finish_non_exhaustive()
    }
}

/// What a server answered (any status: the caller reads it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpReply {
    /// The status code.
    pub status: u16,
    /// The `ETag` header, when there is one.
    pub etag: Option<String>,
    /// The body (empty for a 304).
    pub body: Vec<u8>,
}

/// Why no answer came. Never quotes the URL or the peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// The URL is not an `http` or `https` URL, or holds userinfo.
    #[error("the URL is not usable")]
    BadUrl,
    /// The name did not resolve or the connection was refused.
    #[error("the server could not be reached")]
    Connect,
    /// The handshake failed, or the certificate is not the pinned one.
    #[error("the TLS handshake failed or the certificate is not the expected one")]
    Tls,
    /// The call took longer than its timeout.
    #[error("the server did not answer in time")]
    Timeout,
    /// The body is longer than `max_body`, or the head is too long.
    #[error("the answer is longer than the limit")]
    TooLarge,
    /// A redirect that leaves the origin, or one too many.
    #[error("a redirect that is not followed")]
    Redirect,
    /// The peer did not speak HTTP, or the connection broke.
    #[error("the answer is not a valid HTTP response")]
    Protocol,
}

/// The network, as the engine sees it.
pub trait HttpTransport: Send + Sync + 'static {
    /// `GET` with the bounds of `request`.
    fn get<'a>(&'a self, request: &'a HttpGet) -> BoxFuture<'a, Result<HttpReply, TransportError>>;

    /// `POST` with the bounds of `request`. No redirect is followed: a 3xx is
    /// the answer.
    fn post_json<'a>(&'a self, request: &'a HttpPost) -> BoxFuture<'a, Result<HttpReply, TransportError>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    #[test]
    fn a_pin_is_read_as_mediamtx_reads_it() {
        let plain = Pin::parse(HEX).expect("plain");
        let upper = Pin::parse(&HEX.to_uppercase()).expect("upper");
        let colons: Vec<String> = HEX.as_bytes().chunks(2).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
        let coloned = Pin::parse(&colons.join(":").to_uppercase()).expect("colons");
        let prefixed = Pin::parse(&format!("sha256:{HEX}")).expect("prefix");
        assert_eq!(plain, upper);
        assert_eq!(plain, coloned);
        assert_eq!(plain, prefixed);
        assert_eq!(plain.0[0], 0x00);
        assert_eq!(plain.0[31], 0xff);
    }

    #[test]
    fn a_pin_of_the_wrong_length_or_alphabet_is_refused() {
        assert_eq!(Pin::parse(""), Err(PinError::Malformed));
        assert_eq!(Pin::parse(&HEX[..62]), Err(PinError::Malformed));
        assert_eq!(Pin::parse(&format!("{HEX}00")), Err(PinError::Malformed));
        assert_eq!(Pin::parse(&format!("{}g", &HEX[..63])), Err(PinError::Malformed));
    }

    #[test]
    fn a_pin_is_not_printed() {
        let pin = Pin::parse(HEX).expect("pin");
        assert!(!format!("{pin:?}").contains("0011"));
    }
}
