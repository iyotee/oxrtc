//! WS-Security `UsernameToken` (F18 OVA2): reading the `wsse:Security`
//! header of a request, building the one a camera accepts, and checking one
//! against the password a device holds.
//!
//! The digest is the OASIS UsernameToken Profile 1.0 one:
//! `Base64(SHA-1(nonce bytes + Created + password))`, the `Created` text
//! taken exactly as it was sent. SHA-1 is the protocol's, not a choice: every
//! ONVIF camera speaks this form and no other.
//!
//! Sans-I/O: the nonce and the clock are arguments, so a test is exact and
//! the verifier is a pure function of what it is given.

use base64::Engine as _;
use base64::engine::general_purpose::{GeneralPurpose, STANDARD};
use base64::engine::{DecodePaddingMode, GeneralPurposeConfig};
use sha1::{Digest, Sha1};
use thiserror::Error;

use crate::clock::{DeviceClock, format_utc};
use crate::tree::{Node, tree};
use crate::writer::{Writer, ns};
use crate::xml::Limits;

/// The longest `wsse:Security` element read from bytes.
pub const MAX_HEADER_BYTES: usize = 4096;
/// Nonces a [`NonceCache`] holds by default: 218 authenticated calls a second
/// for the whole 300 s window before an entry has to be forgotten early.
pub const NONCE_CACHE_MAX: usize = 65_536;
/// The default half-width of the accepted `Created` window, in seconds.
pub const WINDOW_SECS: i64 = 300;
/// The longest username or password text read.
const MAX_CREDENTIAL: usize = 256;
/// The longest nonce read, decoded, and the longest encoded.
const MAX_NONCE: usize = 64;
/// Elements in a `wsse:Security` tree read from bytes.
const MAX_NODES: usize = 64;

const TYPE_DIGEST: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-username-token-profile-1.0#PasswordDigest";
const TYPE_TEXT: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-username-token-profile-1.0#PasswordText";
const ENC_BASE64: &str =
    "http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-soap-message-security-1.0#Base64Binary";
/// The 2002/2003 namespace some older cameras still write `Security` in.
const WSSE_LEGACY: &str = "http://schemas.xmlsoap.org/ws/2003/06/secext";

/// Base64 that accepts a missing `=`: cameras differ.
pub(crate) const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// The password element of a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Password {
    /// No `Password` element.
    Absent,
    /// `PasswordText` (the default when no `Type` is given): the password.
    Text(String),
    /// `PasswordDigest`: the base64 digest as sent.
    Digest(String),
}

/// A nonce as sent: its text and the bytes the digest is computed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nonce {
    /// The element's text.
    pub text: String,
    /// What it stands for: base64-decoded (as `EncodingType` says, or by
    /// default), or the text's own bytes when no `EncodingType` is given
    /// and the text is not base64.
    pub bytes: Vec<u8>,
}

/// The optional `wsu:Timestamp` of the header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Timestamp {
    /// Its `Created` text.
    pub created: Option<String>,
    /// Its `Expires` text.
    pub expires: Option<String>,
}

/// One `wsse:UsernameToken`, as the sender wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// `Username`.
    pub username: String,
    /// `Password`.
    pub password: Password,
    /// `Nonce`.
    pub nonce: Option<Nonce>,
    /// `wsu:Created`, exactly as sent (the digest covers this text).
    pub created: Option<String>,
    /// The header's `wsu:Timestamp`, if any.
    pub timestamp: Option<Timestamp>,
}

/// A header that cannot be read as a `UsernameToken`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseError {
    /// The `Security` element is not valid XML within the bounds.
    #[error("malformed security header: {0}")]
    Xml(#[from] crate::xml::Error),
    /// More bytes than [`MAX_HEADER_BYTES`].
    #[error("security header of {0} bytes is over the {MAX_HEADER_BYTES} limit")]
    TooLarge(usize),
    /// Not a `wsse:Security` element.
    #[error("not a wsse:Security element")]
    NotSecurity,
    /// No `UsernameToken` in it.
    #[error("no UsernameToken")]
    NoUsernameToken,
    /// A `UsernameToken` with no `Username`.
    #[error("no Username")]
    NoUsername,
    /// A field longer than this module reads.
    #[error("{0} is too long")]
    TooLong(&'static str),
    /// A `Nonce` whose `EncodingType` is not base64 or whose text is not.
    #[error("unreadable nonce")]
    BadNonce,
}

fn is_security(n: &Node) -> bool {
    n.name.local == "Security" && matches!(n.name.ns.as_deref(), Some(ns::WSSE | WSSE_LEGACY))
}

fn child<'a>(n: &'a Node, local: &str) -> Option<&'a Node> {
    n.children.iter().find(|c| c.name.local == local)
}

fn bounded(n: &Node, what: &'static str, max: usize) -> Result<String, ParseError> {
    let text = n.text_of();
    if text.len() > max {
        return Err(ParseError::TooLong(what));
    }
    Ok(text.to_string())
}

impl Token {
    /// Reads `data`, one `wsse:Security` element, of at most
    /// [`MAX_HEADER_BYTES`] bytes.
    pub fn parse_bytes(data: &[u8]) -> Result<Token, ParseError> {
        if data.len() > MAX_HEADER_BYTES {
            return Err(ParseError::TooLarge(data.len()));
        }
        let limits = Limits { max_bytes: MAX_HEADER_BYTES, ..Limits::DEFAULT };
        Token::from_security(&tree(data, limits, MAX_NODES)?)
    }

    /// The token of the `Security` block among an envelope's header blocks:
    /// `None` when the envelope has none.
    pub fn from_header(blocks: &[Node]) -> Option<Result<Token, ParseError>> {
        blocks.iter().find(|b| is_security(b)).map(Token::from_security)
    }

    /// Reads a `wsse:Security` element.
    pub fn from_security(security: &Node) -> Result<Token, ParseError> {
        if !is_security(security) {
            return Err(ParseError::NotSecurity);
        }
        let ut = child(security, "UsernameToken").ok_or(ParseError::NoUsernameToken)?;
        let username = child(ut, "Username").ok_or(ParseError::NoUsername)?;
        let username = bounded(username, "Username", MAX_CREDENTIAL)?;
        let password = match child(ut, "Password") {
            None => Password::Absent,
            Some(p) => {
                let value = bounded(p, "Password", MAX_CREDENTIAL)?;
                match p.attrs.iter().find(|(q, _)| q.local == "Type").map(|(_, v)| v.as_str()) {
                    Some(t) if t.ends_with("#PasswordDigest") => Password::Digest(value),
                    _ => Password::Text(value),
                }
            }
        };
        let nonce = child(ut, "Nonce").map(read_nonce).transpose()?;
        let created = child(ut, "Created").map(|c| bounded(c, "Created", 64)).transpose()?;
        let timestamp = child(security, "Timestamp").map(|t| -> Result<Timestamp, ParseError> {
            Ok(Timestamp {
                created: child(t, "Created").map(|c| bounded(c, "Created", 64)).transpose()?,
                expires: child(t, "Expires").map(|c| bounded(c, "Expires", 64)).transpose()?,
            })
        });
        Ok(Token { username, password, nonce, created, timestamp: timestamp.transpose()? })
    }
}

fn read_nonce(n: &Node) -> Result<Nonce, ParseError> {
    let text = bounded(n, "Nonce", MAX_NONCE * 2)?;
    let encoding = n.attrs.iter().find(|(q, _)| q.local == "EncodingType").map(|(_, v)| v.as_str());
    let bytes = match encoding {
        Some(e) if e.ends_with("#Base64Binary") => LENIENT.decode(&text).map_err(|_| ParseError::BadNonce)?,
        Some(_) => return Err(ParseError::BadNonce),
        // No EncodingType: base64 by the profile's default; a sender whose
        // nonce is not base64 digests its own text.
        None => LENIENT.decode(&text).unwrap_or_else(|_| text.clone().into_bytes()),
    };
    if bytes.len() > MAX_NONCE {
        return Err(ParseError::BadNonce);
    }
    Ok(Nonce { text, bytes })
}

/// `Base64(SHA-1(nonce + created + password))`.
pub fn password_digest(nonce: &[u8], created: &str, password: &str) -> String {
    STANDARD.encode(digest_bytes(nonce, created, password))
}

pub(crate) fn digest_bytes(nonce: &[u8], created: &str, password: &str) -> [u8; 20] {
    let mut h = Sha1::new();
    h.update(nonce);
    h.update(created.as_bytes());
    h.update(password.as_bytes());
    h.finalize().into()
}

/// The form of password a built header carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordForm {
    /// `PasswordDigest`, with a nonce and `Created`: what every camera takes.
    Digest,
    /// `PasswordText`: the fallback for a device that wants no digest.
    Text,
}

/// The `wsse:Security` header block (a fragment for
/// [`crate::soap::EnvelopeBuilder::header_fragment`]) a camera accepts.
/// `nonce` is 16 random bytes the caller drew; `Created` is `local_now`
/// shifted by `clock` to the camera's own time, in the
/// `2026-12-01T10:15:30Z` form every camera takes.
pub fn build_header(
    username: &str,
    password: &str,
    form: PasswordForm,
    nonce: &[u8; 16],
    local_now: i64,
    clock: DeviceClock,
) -> String {
    let created = format_utc(clock.device_time(local_now));
    let mut w = Writer::new();
    w.open("wsse", "Security", &[("xmlns:wsse", ns::WSSE), ("xmlns:wsu", ns::WSU)]);
    w.open("wsse", "UsernameToken", &[]);
    w.element("wsse", "Username", &[], username);
    match form {
        PasswordForm::Digest => {
            w.element("wsse", "Password", &[("Type", TYPE_DIGEST)], &password_digest(nonce, &created, password));
            w.element("wsse", "Nonce", &[("EncodingType", ENC_BASE64)], &STANDARD.encode(nonce));
            w.element("wsu", "Created", &[], &created);
        }
        PasswordForm::Text => {
            w.element("wsse", "Password", &[("Type", TYPE_TEXT)], password);
        }
    }
    w.close("wsse", "UsernameToken");
    w.close("wsse", "Security");
    w.finish()
}

pub use crate::wsse_verify::{AuthFault, NonceCache, Window, verify};

#[cfg(test)]
#[path = "wsse_tests.rs"]
mod tests;
