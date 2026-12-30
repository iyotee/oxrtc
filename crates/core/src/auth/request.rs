//! What a listener hands the authorizer: the credential its protocol carried
//! and the facts about the request.

use std::fmt;
use std::net::IpAddr;

use super::{Action, Protocol};

/// The hash a Digest response was computed with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DigestAlgorithm {
    /// MD5, RFC 2617 (what cameras and gortsplib clients speak).
    Md5,
    /// SHA-256, RFC 7616.
    Sha256,
}

/// A Digest `Authorization` header, parsed by the listener and not checked.
#[derive(Clone, PartialEq, Eq)]
pub struct DigestResponse {
    /// `username`.
    pub username: String,
    /// `realm`.
    pub realm: String,
    /// `nonce`.
    pub nonce: String,
    /// `uri`.
    pub uri: String,
    /// The request method the response covers.
    pub method: String,
    /// `response`, the client's proof.
    pub response: String,
    /// `qop`, when the client used one.
    pub qop: Option<String>,
    /// `nc`, with a `qop`.
    pub nc: Option<String>,
    /// `cnonce`, with a `qop`.
    pub cnonce: Option<String>,
    /// `algorithm`.
    pub algorithm: DigestAlgorithm,
}

impl fmt::Debug for DigestResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DigestResponse")
            .field("username", &self.username)
            .field("response", &"***")
            .finish_non_exhaustive()
    }
}

/// What the client sent to prove who it is.
#[derive(Clone, PartialEq, Eq, Default)]
pub enum Credentials {
    /// Nothing.
    #[default]
    None,
    /// A user and a password: Basic, the userinfo of an RTSP, RTMP or SRT
    /// address, a login form.
    Password {
        /// The user name as sent.
        user: String,
        /// The password as sent.
        pass: String,
    },
    /// A bearer token, a `?token=` or `?jwt=`, a signed link.
    Token(String),
    /// An RTSP (or any HTTP Digest) response.
    Digest(Box<DigestResponse>),
    /// The identity a trusted proxy asserted. Only the API listener builds it
    /// and only for a trusted peer.
    ProxyUser(String),
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Credentials::None => f.write_str("None"),
            Credentials::Password { user, .. } => write!(f, "Password({user:?}, ***)"),
            Credentials::Token(_) => f.write_str("Token(***)"),
            Credentials::Digest(response) => write!(f, "Digest({:?}, ***)", response.username),
            Credentials::ProxyUser(user) => write!(f, "ProxyUser({user:?})"),
        }
    }
}

impl Credentials {
    /// Whether the client sent nothing at all.
    pub fn is_none(&self) -> bool {
        matches!(self, Credentials::None)
    }
}

/// One question to the authorizer.
#[derive(Debug, Clone)]
pub struct AuthRequest<'a> {
    /// What the client asks to do.
    pub action: Action,
    /// The stream name for the actions that need one, `""` otherwise.
    pub path: &'a str,
    /// The protocol the request came through.
    pub protocol: Protocol,
    /// The client: the peer, or the address a trusted proxy reports (never the
    /// peer when it is not trusted).
    pub ip: IpAddr,
    /// The TCP peer itself is loopback (never derived from a header).
    pub peer_is_loopback: bool,
    /// The TCP peer is one of `auth.trusted_proxies`.
    pub peer_trusted_proxy: bool,
    /// What the client sent.
    pub credentials: Credentials,
    /// The raw query: a token may be in it; only ever logged redacted.
    pub query: &'a str,
    /// The `User-Agent`, cut to 256 printable characters by the caller.
    pub user_agent: &'a str,
    /// The connection or session id (MediaMTX's `id`), never a secret.
    pub session: Option<&'a str>,
    /// TLS, or a proxy that said https.
    pub secure: bool,
    /// The `Host` the client named, when the protocol has one (an HTTP
    /// backend asked with `extended` receives it).
    pub host: Option<&'a str>,
    /// The `X-Forwarded-For` of a trusted proxy, as written.
    pub forwarded_for: Option<&'a str>,
}

impl<'a> AuthRequest<'a> {
    /// A request with nothing but its essentials: no credential, no query, not
    /// loopback, not secure. The listener sets the rest.
    pub fn new(action: Action, path: &'a str, protocol: Protocol, ip: IpAddr) -> Self {
        Self {
            action,
            path,
            protocol,
            ip,
            peer_is_loopback: ip.is_loopback(),
            peer_trusted_proxy: false,
            credentials: Credentials::None,
            query: "",
            user_agent: "",
            session: None,
            secure: false,
            host: None,
            forwarded_for: None,
        }
    }

    /// The same request carrying `credentials`.
    #[must_use]
    pub fn with_credentials(mut self, credentials: Credentials) -> Self {
        self.credentials = credentials;
        self
    }
}
