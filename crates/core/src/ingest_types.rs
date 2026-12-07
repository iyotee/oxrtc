//! What a protocol hands to [`crate::Ingest`] and what it gets back: the
//! limits, the request, the refusals and the admission.

use std::net::SocketAddr;

use thiserror::Error;

use crate::authz::Credentials;
use crate::error::HubError;
use crate::ingest_names::{NameRefusal, PublishPolicy};

/// What an [`Ingest`] admits.
#[derive(Debug, Clone)]
pub struct IngestConfig {
    /// Publications at once, over every protocol (MediaMTX has none).
    pub max_publishers: usize,
    /// Publications at once from one address ([`PerIpLimit`]'s grouping).
    pub max_per_address: usize,
    /// A client that publishes into a stream that has a publisher replaces
    /// it, which is closed (MediaMTX's `overridePublisher`, default true);
    /// false: the newcomer is refused ([`PublishRefusal::AlreadyPublishing`]).
    pub override_publisher: bool,
    /// What each protocol may open ([`Self::with_policy`]); a protocol that
    /// is not listed is [`PublishPolicy::Off`].
    pub policies: Vec<(&'static str, PublishPolicy)>,
}

impl Default for IngestConfig {
    fn default() -> Self {
        Self { max_publishers: 64, max_per_address: 16, override_publisher: true, policies: Vec::new() }
    }
}

impl IngestConfig {
    /// What `protocol` may do: `policy` in place of the default
    /// ([`PublishPolicy::Off`]).
    pub fn with_policy(mut self, protocol: &'static str, policy: PublishPolicy) -> Self {
        self.policies.retain(|(name, _)| *name != protocol);
        self.policies.push((protocol, policy));
        self
    }

    /// What `protocol` may do.
    pub fn policy(&self, protocol: &str) -> PublishPolicy {
        self.policies.iter().find(|(name, _)| *name == protocol).map(|(_, policy)| *policy).unwrap_or_default()
    }
}

/// What a client asks, as its protocol's server read it.
#[derive(Debug, Clone, Copy)]
pub struct PublishRequest<'a> {
    /// `rtsp`, `rtmp`, `whip`, `srt`...: names its [`PublishPolicy`].
    pub protocol: &'static str,
    /// The path or stream name the client named, as it named it.
    pub path: &'a str,
    /// The client.
    pub peer: SocketAddr,
    /// What it sent as credentials, if anything.
    pub credentials: Option<&'a Credentials>,
}

/// Why a client may not publish. The protocol turns each into its own answer
/// (RTSP: 403, 401, 404, 454...).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PublishRefusal {
    /// The protocol's policy is `off`.
    #[error("publishing is not enabled")]
    Disabled,
    /// Credentials are needed and none came: challenge.
    #[error("authentication required")]
    NeedCredentials,
    /// Credentials came and are wrong.
    #[error("authentication failed")]
    BadCredentials,
    /// No credential would do.
    #[error("forbidden")]
    Forbidden,
    /// The name is not one a client may publish under.
    #[error("{0}")]
    BadName(NameRefusal),
    /// No stream of that name, under a policy that makes none.
    #[error("no such stream")]
    NoSuchStream,
    /// The stream has a publisher and the configuration keeps it
    /// ([`IngestConfig::override_publisher`]).
    #[error("path already has a publisher")]
    AlreadyPublishing,
    /// [`IngestConfig::max_publishers`] reached.
    #[error("too many publishers")]
    TooManyPublishers,
    /// [`IngestConfig::max_per_address`] reached for this address.
    #[error("too many publishers from this address")]
    TooManyFromAddress,
    /// The hub holds as many streams as it may.
    #[error("too many streams")]
    TooManyStreams,
    /// The stream holds as many sources as it may.
    #[error("too many sources in this stream")]
    TooManySources,
    /// The stream cannot take a publisher (an entry the hub refused).
    #[error("publishing is unavailable for this stream")]
    Unavailable,
}

/// A request that passed [`Ingest::check`]: what [`Ingest::claim`] takes.
#[derive(Debug, Clone)]
pub struct Admission {
    pub(crate) protocol: &'static str,
    pub(crate) peer: SocketAddr,
    pub(crate) stream: String,
    pub(crate) sources: Vec<String>,
    pub(crate) policy: PublishPolicy,
    pub(crate) user: Option<String>,
}

impl Admission {
    /// The stream the client's path named.
    pub fn stream(&self) -> &str {
        &self.stream
    }

    /// The user the authorizer let in, when it knows one.
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }
}

/// A refusal of the hub's as the publisher is told it.
pub(crate) fn refusal_of(error: HubError) -> PublishRefusal {
    match error {
        HubError::BadName => PublishRefusal::BadName(NameRefusal::Invalid),
        HubError::TooManyStreams => PublishRefusal::TooManyStreams,
        HubError::TooManySources => PublishRefusal::TooManySources,
        HubError::NoSources | HubError::Spec { .. } => PublishRefusal::Unavailable,
    }
}
