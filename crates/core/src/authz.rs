//! Who may publish into a stream, who may read one: the question every
//! protocol server asks before it opens a session.
//!
//! The core knows no protocol and no user database. A server asks an
//! [`Authorizer`] with what the peer sent ([`Credentials`], once the server
//! has read them off its own wire) and obeys the [`Verdict`]. What ships here
//! is [`StaticAuthorizer`]: one publish credential, one read credential, and
//! loopback peers that may be let in without one. A users-and-permissions
//! authorizer replaces it by implementing the same trait.

use std::fmt;
use std::net::SocketAddr;

use subtle::ConstantTimeEq;

/// What the peer asks to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Send media into a stream.
    Publish,
    /// Receive a stream's media.
    Read,
}

/// A secret that never prints.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps `secret`.
    pub fn new(secret: impl Into<String>) -> Self {
        Self(secret.into())
    }

    /// The text, for the one place that compares or hashes it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// A user name and the secret the peer gave with it (Basic's password, or the
/// one a protocol that does its own challenge looked up with
/// [`Authorizer::secret`] and verified).
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    /// The user name.
    pub user: String,
    /// What it gave.
    pub secret: Secret,
}

impl Credentials {
    /// Credentials of `user`.
    pub fn new(user: impl Into<String>, secret: impl Into<String>) -> Self {
        Self { user: user.into(), secret: Secret::new(secret) }
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials").field("user", &self.user).field("secret", &"***").finish()
    }
}

/// One question to an [`Authorizer`].
#[derive(Debug, Clone, Copy)]
pub struct AuthRequest<'a> {
    /// What is asked.
    pub action: Action,
    /// `rtsp`, `rtmp`, `whip`, `srt`...
    pub protocol: &'static str,
    /// The path or stream name the peer named, as it named it.
    pub path: &'a str,
    /// The peer.
    pub peer: SocketAddr,
    /// What it sent, if it sent anything.
    pub credentials: Option<&'a Credentials>,
}

/// The answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Let in, as this user when the authorizer knows one.
    Allow {
        /// The user the peer is.
        user: Option<String>,
    },
    /// Credentials are needed and none came: the protocol challenges (RTSP
    /// 401 with a `WWW-Authenticate`).
    NeedCredentials,
    /// Credentials came and are wrong. The protocol answers 401 again and
    /// delays itself, as it does for a failed login anywhere else.
    BadCredentials,
    /// No credential would do: refused (RTSP 403).
    Forbidden,
}

/// Decides what a peer may do.
pub trait Authorizer: Send + Sync + 'static {
    /// The verdict for `request`.
    fn authorize(&self, request: &AuthRequest<'_>) -> Verdict;

    /// The secret of `user` for `action`, for a protocol that verifies a
    /// Digest response itself and so needs the secret, not a comparison. `None`
    /// (the default): there is none, or the authorizer keeps none in the
    /// clear, and the protocol offers Basic only.
    fn secret(&self, action: Action, user: &str) -> Option<Secret> {
        let _ = (action, user);
        None
    }
}

/// One user name and its secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential {
    user: String,
    secret: Secret,
}

impl Credential {
    /// The credential of `user`.
    pub fn new(user: impl Into<String>, secret: impl Into<String>) -> Self {
        Self { user: user.into(), secret: Secret::new(secret) }
    }

    /// Whether `given` is this credential: both fields compared in constant
    /// time, so that how long the answer takes says nothing of either.
    fn matches(&self, given: &Credentials) -> bool {
        let user = self.user.as_bytes().ct_eq(given.user.as_bytes());
        let secret = self.secret.expose().as_bytes().ct_eq(given.secret.expose().as_bytes());
        bool::from(user & secret)
    }
}

/// One publish credential and one read credential, the whole of today's
/// configuration (`rtsp.publish_username`, `rtsp.username`...).
///
/// - A peer on loopback is let in without a credential when
///   [`Self::loopback_free`] says so (go2rtc's way: its loopback needs none).
/// - Otherwise publishing needs the publish credential, and with none
///   configured nobody off loopback may publish ([`Verdict::Forbidden`]): what
///   opens the server stays closed until the file gives a credential.
/// - Reading needs the read credential when there is one, else it is open.
#[derive(Debug, Clone, Default)]
pub struct StaticAuthorizer {
    publish: Option<Credential>,
    read: Option<Credential>,
    loopback_free: bool,
}

impl StaticAuthorizer {
    /// No credential, loopback closed too: nobody publishes, anybody reads.
    pub fn new() -> Self {
        Self::default()
    }

    /// Publishing needs `credential`.
    pub fn with_publish(mut self, credential: Credential) -> Self {
        self.publish = Some(credential);
        self
    }

    /// Reading needs `credential`.
    pub fn with_read(mut self, credential: Credential) -> Self {
        self.read = Some(credential);
        self
    }

    /// A peer on loopback needs no credential, to publish or to read.
    pub fn loopback_free(mut self, free: bool) -> Self {
        self.loopback_free = free;
        self
    }

    fn check(&self, expected: Option<&Credential>, request: &AuthRequest<'_>) -> Verdict {
        match (expected, request.credentials) {
            (Some(expected), Some(given)) if expected.matches(given) => {
                Verdict::Allow { user: Some(given.user.clone()) }
            }
            (Some(_), Some(_)) => Verdict::BadCredentials,
            (Some(_), None) => Verdict::NeedCredentials,
            (None, _) => Verdict::Allow { user: None },
        }
    }
}

impl Authorizer for StaticAuthorizer {
    fn authorize(&self, request: &AuthRequest<'_>) -> Verdict {
        if self.loopback_free && request.peer.ip().to_canonical().is_loopback() {
            return Verdict::Allow { user: request.credentials.map(|c| c.user.clone()) };
        }
        match request.action {
            Action::Publish => match &self.publish {
                Some(_) => self.check(self.publish.as_ref(), request),
                None => Verdict::Forbidden,
            },
            Action::Read => self.check(self.read.as_ref(), request),
        }
    }

    fn secret(&self, action: Action, user: &str) -> Option<Secret> {
        let credential = match action {
            Action::Publish => self.publish.as_ref(),
            Action::Read => self.read.as_ref(),
        };
        credential.filter(|c| bool::from(c.user.as_bytes().ct_eq(user.as_bytes()))).map(|c| c.secret.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(auth: &StaticAuthorizer, action: Action, peer: &str, given: Option<&Credentials>) -> Verdict {
        auth.authorize(&AuthRequest {
            action,
            protocol: "rtsp",
            path: "cam",
            peer: peer.parse().unwrap(),
            credentials: given,
        })
    }

    #[test]
    fn a_secret_never_prints() {
        let given = Credentials::new("alice", "hunter2");
        assert!(!format!("{given:?} {:?}", Credential::new("alice", "hunter2")).contains("hunter2"));
    }

    #[test]
    fn publishing_needs_the_publish_credential_off_loopback() {
        let auth = StaticAuthorizer::new().with_publish(Credential::new("cam", "s3cret")).loopback_free(true);
        let right = Credentials::new("cam", "s3cret");
        let wrong = Credentials::new("cam", "s3cre");
        let other = Credentials::new("Cam", "s3cret");
        let lan = "192.168.1.9:5000";
        assert_eq!(ask(&auth, Action::Publish, lan, None), Verdict::NeedCredentials);
        assert_eq!(ask(&auth, Action::Publish, lan, Some(&wrong)), Verdict::BadCredentials);
        assert_eq!(ask(&auth, Action::Publish, lan, Some(&other)), Verdict::BadCredentials);
        assert_eq!(ask(&auth, Action::Publish, lan, Some(&right)), Verdict::Allow { user: Some("cam".into()) });
    }

    #[test]
    fn nobody_off_loopback_publishes_where_the_file_gave_no_credential() {
        let auth = StaticAuthorizer::new().loopback_free(true);
        assert_eq!(ask(&auth, Action::Publish, "192.168.1.9:5000", None), Verdict::Forbidden);
        assert_eq!(
            ask(&auth, Action::Publish, "192.168.1.9:5000", Some(&Credentials::new("a", "b"))),
            Verdict::Forbidden
        );
        assert_eq!(ask(&auth, Action::Publish, "127.0.0.1:5000", None), Verdict::Allow { user: None });
        assert_eq!(ask(&auth, Action::Publish, "[::1]:5000", None), Verdict::Allow { user: None });
        assert_eq!(ask(&auth, Action::Publish, "[::ffff:127.0.0.1]:5000", None), Verdict::Allow { user: None });
        let closed = StaticAuthorizer::new();
        assert_eq!(ask(&closed, Action::Publish, "127.0.0.1:5000", None), Verdict::Forbidden);
    }

    #[test]
    fn reading_is_open_until_a_read_credential_is_set() {
        let open = StaticAuthorizer::new();
        assert_eq!(ask(&open, Action::Read, "192.168.1.9:1", None), Verdict::Allow { user: None });
        let shut = StaticAuthorizer::new().with_read(Credential::new("viewer", "pw"));
        assert_eq!(ask(&shut, Action::Read, "192.168.1.9:1", None), Verdict::NeedCredentials);
        let given = Credentials::new("viewer", "pw");
        assert_eq!(
            ask(&shut, Action::Read, "192.168.1.9:1", Some(&given)),
            Verdict::Allow { user: Some("viewer".into()) }
        );
        assert_eq!(
            ask(&shut, Action::Read, "127.0.0.1:1", None),
            Verdict::NeedCredentials,
            "loopback is not free here"
        );
    }

    #[test]
    fn a_digest_protocol_reads_the_secret_of_the_user_it_was_asked_for() {
        let auth = StaticAuthorizer::new().with_publish(Credential::new("cam", "s3cret"));
        assert_eq!(auth.secret(Action::Publish, "cam").as_ref().map(Secret::expose), Some("s3cret"));
        assert_eq!(auth.secret(Action::Publish, "other"), None);
        assert_eq!(auth.secret(Action::Read, "cam"), None);
    }
}
