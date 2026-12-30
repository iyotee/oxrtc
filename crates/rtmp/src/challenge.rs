//! The client's answer to an authentication challenge (CLI2, D92): what an
//! RTMP server that wants credentials says in the description of its rejected
//! `connect`, and the query the client appends to the application to answer.
//!
//! Pure: no socket, no clock, no random source of its own (the client's
//! nonce is an argument; [`client_challenge`] draws one). The two schemes in
//! use are Adobe's (`authmod=adobe`, Flash Media Server and what it inspired)
//! and Limelight's (`authmod=llnw`); the Adobe one is what FFmpeg, rtmpdump
//! and the mobile encoders speak.
//!
//! The description is the server's, so it is read as hostile: bounded to
//! [`MAX_DESCRIPTION`] bytes, every value to [`MAX_FIELD`] bytes of printable
//! ASCII, and nothing in it is ever executed or looked up.

use std::fmt;
use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use md5::{Digest, Md5};

/// The longest `description` read (what comes after is ignored).
pub const MAX_DESCRIPTION: usize = 2048;
/// The longest value of a field of the challenge (`salt`, `nonce`, ...).
pub const MAX_FIELD: usize = 256;

/// What a server's rejection of a `connect` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    /// The server wants credentials, in the scheme the challenge names.
    NeedAuth(Challenge),
    /// The server refused the credentials sent (or the user): trying again
    /// with the same ones is pointless.
    Failed(Failure),
    /// Not an authentication challenge this client speaks (another `authmod`,
    /// no `reason`, a malformed field): the rejection is final.
    Unsupported,
}

/// Why a server refused credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// `reason=authfailed`: wrong password.
    BadCredentials,
    /// `reason=nosuchuser`.
    NoSuchUser,
    /// Any other reason, as the server wrote it (bounded).
    Other(String),
}

/// A challenge, by scheme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Challenge {
    /// `authmod=adobe`.
    Adobe(AdobeChallenge),
    /// `authmod=llnw`.
    Llnw(LlnwChallenge),
}

/// Adobe's challenge: `?reason=needauth&user=&salt=&challenge=&opaque=`, each
/// value empty when the server left it out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdobeChallenge {
    /// The user the server names (FFmpeg answers for this one, not for the
    /// URL's, when it is not empty).
    pub user: String,
    /// The salt of the user's stored hash.
    pub salt: String,
    /// The server's challenge.
    pub challenge: String,
    /// The opaque value the server wants echoed back.
    pub opaque: String,
}

/// Limelight's challenge: `?reason=needauth&user=&nonce=`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlnwChallenge {
    /// The user the server names.
    pub user: String,
    /// The server's nonce, empty before the user step.
    pub nonce: String,
}

/// Why an answer could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthError {
    /// The user name would break the query it goes into (`&`, `?`, `#`, a
    /// space or a control character), or is empty.
    InvalidUser,
    /// The client's nonce is not 1 to 32 hexadecimal digits.
    InvalidNonce,
    /// The random source failed.
    Random,
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidUser => {
                "the user name cannot be put in a query (empty, or with & ? # space or a control character)"
            }
            Self::InvalidNonce => "the client's nonce is not 1 to 32 hexadecimal digits",
            Self::Random => "the random source failed",
        })
    }
}

impl std::error::Error for AuthError {}

/// What the answer is made from. The password is only ever hashed.
pub struct Credentials<'a> {
    /// The user of the URL (`rtmp://user:pass@host/...`).
    pub user: &'a str,
    /// Its password.
    pub password: &'a str,
    /// The application the `connect` names (Limelight hashes it).
    pub app: &'a str,
    /// Whether the client publishes (Limelight hashes the verb).
    pub publishing: bool,
}

impl fmt::Debug for Credentials<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("user", &self.user)
            .field("password", &"<hidden>")
            .field("app", &self.app)
            .field("publishing", &self.publishing)
            .finish()
    }
}

/// Reads the `description` of a rejected `connect` (`NetConnection.Connect.
/// Rejected`): `[ AccessManager.Reject ] : [ authmod=adobe ] : ?reason=
/// needauth&user=&salt=&challenge=&opaque=`, or Limelight's `[ code=403 need
/// auth; authmod=llnw ] : ?reason=needauth&user=&nonce=`.
#[must_use]
pub fn parse_rejection(description: &str) -> Rejection {
    let text = bounded(description);
    let Some(query) = text.find("?reason=").and_then(|at| text.get(at + 1..)) else {
        // The first answer of an FMS or a Wowza names only the scheme
        // (`code=403 need auth; authmod=adobe`): the client says who it is.
        if !text.contains("code=403 need auth") {
            return Rejection::Unsupported;
        }
        return who_are_you(text);
    };
    let Some(fields) = Fields::parse(query) else { return Rejection::Unsupported };
    match fields.get("reason") {
        "needauth" => {
            if text.contains("authmod=adobe") {
                Rejection::NeedAuth(Challenge::Adobe(AdobeChallenge {
                    user: fields.get("user").to_owned(),
                    salt: fields.get("salt").to_owned(),
                    challenge: fields.get("challenge").to_owned(),
                    opaque: fields.get("opaque").to_owned(),
                }))
            } else if text.contains("authmod=llnw") {
                Rejection::NeedAuth(Challenge::Llnw(LlnwChallenge {
                    user: fields.get("user").to_owned(),
                    nonce: fields.get("nonce").to_owned(),
                }))
            } else {
                Rejection::Unsupported
            }
        }
        "authfailed" => Rejection::Failed(Failure::BadCredentials),
        "nosuchuser" => Rejection::Failed(Failure::NoSuchUser),
        "" => Rejection::Unsupported,
        other => Rejection::Failed(Failure::Other(other.to_owned())),
    }
}

/// The challenge with nothing in it, of the scheme `text` names.
fn who_are_you(text: &str) -> Rejection {
    let empty = String::new;
    if text.contains("authmod=adobe") {
        let challenge = AdobeChallenge { user: empty(), salt: empty(), challenge: empty(), opaque: empty() };
        Rejection::NeedAuth(Challenge::Adobe(challenge))
    } else if text.contains("authmod=llnw") {
        Rejection::NeedAuth(Challenge::Llnw(LlnwChallenge { user: empty(), nonce: empty() }))
    } else {
        Rejection::Unsupported
    }
}

/// The text cut at [`MAX_DESCRIPTION`] bytes, on a character boundary.
fn bounded(text: &str) -> &str {
    if text.len() <= MAX_DESCRIPTION {
        return text;
    }
    let mut end = MAX_DESCRIPTION;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

/// The `key=value` pairs of a query, values checked.
struct Fields<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Fields<'a> {
    /// `None` when a value is longer than [`MAX_FIELD`] or holds a byte that
    /// is not printable ASCII.
    fn parse(query: &'a str) -> Option<Self> {
        let mut pairs = Vec::new();
        for part in query.split('&') {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            if value.len() > MAX_FIELD || !value.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'?' | b'#')) {
                return None;
            }
            pairs.push((key, value));
        }
        Some(Self(pairs))
    }

    /// The first value of `key`, empty when absent.
    fn get(&self, key: &str) -> &'a str {
        self.0.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| v)
    }
}

impl Challenge {
    /// The query that answers this challenge, to put behind the application
    /// of the next `connect` (see [`with_query`]).
    ///
    /// A challenge that carries nothing to answer yet (Adobe with no salt,
    /// challenge or opaque; Limelight with no nonce) is the server asking
    /// *who* first: the answer is `?authmod=...&user=<user>` and the server's
    /// reply to that one carries the material. FFmpeg answers the empty one
    /// with a response computed on empty values, which no server accepts; this
    /// is the form Adobe's documentation and rtmpdump use.
    ///
    /// `client_challenge` is the client's own nonce ([`client_challenge`]).
    ///
    /// # Errors
    /// [`AuthError`] when the user or the nonce cannot be used.
    pub fn answer(&self, who: &Credentials<'_>, client_challenge: &str) -> Result<String, AuthError> {
        match self {
            Self::Adobe(adobe) => adobe.answer(who, client_challenge),
            Self::Llnw(llnw) => llnw.answer(who, client_challenge),
        }
    }
}

impl AdobeChallenge {
    /// Nothing to answer with yet: the server only asked who the user is.
    #[must_use]
    pub fn asks_for_user(&self) -> bool {
        self.salt.is_empty() && self.challenge.is_empty() && self.opaque.is_empty()
    }

    fn answer(&self, who: &Credentials<'_>, client_challenge: &str) -> Result<String, AuthError> {
        let user = pick_user(&self.user, who.user)?;
        if self.asks_for_user() {
            return Ok(format!("?authmod=adobe&user={user}"));
        }
        check_nonce(client_challenge)?;
        // base64(md5(base64(md5(user + salt + password)) + opaque + nonce)):
        // the opaque value when the server sent one, its challenge otherwise
        // (FFmpeg 8.0.1 and rtmpdump agree where the server sends only one).
        let inner = STANDARD.encode(md5(&[user.as_bytes(), self.salt.as_bytes(), who.password.as_bytes()]));
        let mix = if self.opaque.is_empty() { &self.challenge } else { &self.opaque };
        let response = STANDARD.encode(md5(&[inner.as_bytes(), mix.as_bytes(), client_challenge.as_bytes()]));
        Ok(format!(
            "?authmod=adobe&user={user}&challenge={client_challenge}&response={response}&opaque={}",
            self.opaque
        ))
    }
}

impl LlnwChallenge {
    fn answer(&self, who: &Credentials<'_>, client_challenge: &str) -> Result<String, AuthError> {
        let user = pick_user(&self.user, who.user)?;
        if self.nonce.is_empty() {
            return Ok(format!("?authmod=llnw&user={user}"));
        }
        check_nonce(client_challenge)?;
        // HTTP-digest shaped: realm "live", qop "auth", the verb and the
        // application as the URI, a single use of the nonce count.
        let realm = "live";
        let qop = "auth";
        let nc = "00000001";
        let method = if who.publishing { "publish" } else { "play" };
        let ha1 = hex(&md5(&[user.as_bytes(), b":", realm.as_bytes(), b":", who.password.as_bytes()]));
        let ha2 = hex(&md5(&[method.as_bytes(), b":/", who.app.as_bytes()]));
        let response = hex(&md5(&[
            ha1.as_bytes(),
            b":",
            self.nonce.as_bytes(),
            b":",
            nc.as_bytes(),
            b":",
            client_challenge.as_bytes(),
            b":",
            qop.as_bytes(),
            b":",
            ha2.as_bytes(),
        ]));
        Ok(format!(
            "?authmod=llnw&user={user}&nonce={}&cnonce={client_challenge}&nc={nc}&response={response}",
            self.nonce
        ))
    }
}

/// The user the answer is for: the server's when it named one, the URL's
/// otherwise; checked for the query it is going into.
fn pick_user<'a>(server: &'a str, url: &'a str) -> Result<&'a str, AuthError> {
    let user = if server.is_empty() { url } else { server };
    let fits = !user.is_empty()
        && user.len() <= MAX_FIELD
        && user.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'&' | b'?' | b'#'));
    if fits { Ok(user) } else { Err(AuthError::InvalidUser) }
}

fn check_nonce(text: &str) -> Result<(), AuthError> {
    if (1..=32).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(AuthError::InvalidNonce)
    }
}

fn md5(parts: &[&[u8]]) -> [u8; 16] {
    let mut hash = Md5::new();
    for part in parts {
        hash.update(part);
    }
    hash.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// A fresh client nonce: 8 hexadecimal digits, as FFmpeg writes it.
///
/// # Errors
/// [`AuthError::Random`] when the system's random source fails.
pub fn client_challenge() -> Result<String, AuthError> {
    let mut bytes = [0u8; 4];
    aws_lc_rs::rand::fill(&mut bytes).map_err(|_| AuthError::Random)?;
    Ok(hex(&bytes))
}

/// The application with the answer's query behind it: `live` and
/// `?authmod=adobe&user=a` make `live?authmod=adobe&user=a`; an application
/// that carries a query already (`live?x=1`) gets `&authmod=...`.
#[must_use]
pub fn with_query(app: &str, query: &str) -> String {
    match (app.contains('?'), query.strip_prefix('?')) {
        (true, Some(rest)) => format!("{app}&{rest}"),
        _ => format!("{app}{query}"),
    }
}

#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing {
    use super::{
        Challenge, Credentials, MAX_DESCRIPTION, MAX_FIELD, Rejection, client_challenge, parse_rejection, with_query,
    };

    /// What the fuzz target `rtmp_reject` and its proptest twins hold any
    /// description to: reading never panics; every string it returns is within
    /// [`MAX_FIELD`] bytes of printable ASCII; the answer to what was read is
    /// a query that parses back as its own fields, never holds the password,
    /// and never breaks out of the application it is appended to.
    ///
    /// # Errors
    /// What was violated, as text.
    pub fn rejection_invariants(description: &str) -> Result<(), String> {
        let read = parse_rejection(description);
        let challenge = match &read {
            Rejection::NeedAuth(challenge) => challenge,
            Rejection::Failed(_) | Rejection::Unsupported => return Ok(()),
        };
        let values: Vec<&str> = match challenge {
            Challenge::Adobe(a) => vec![&a.user, &a.salt, &a.challenge, &a.opaque],
            Challenge::Llnw(l) => vec![&l.user, &l.nonce],
        };
        if description.len() <= MAX_DESCRIPTION
            && values.iter().any(|v| v.len() > MAX_FIELD || !v.bytes().all(|b| b.is_ascii_graphic()))
        {
            return Err("a value read is over the bound or not printable ASCII".to_owned());
        }
        let password = "pa55word-never-shown";
        let who = Credentials { user: "fallback", password, app: "live", publishing: true };
        let nonce = client_challenge().map_err(|e| e.to_string())?;
        let Ok(query) = challenge.answer(&who, &nonce) else { return Ok(()) };
        if query.contains(password) {
            return Err("the password is in the answer".to_owned());
        }
        if !query.starts_with("?authmod=")
            || query.contains('#')
            || query.contains(' ')
            || query.matches('?').count() != 1
        {
            return Err(format!("the answer is not one query: {query}"));
        }
        let joined = with_query("live", &query);
        if joined.matches('?').count() != 1 {
            return Err("the answer broke the application it was appended to".to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "challenge_tests.rs"]
mod tests;
