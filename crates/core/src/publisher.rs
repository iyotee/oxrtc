//! The `publisher:` source: a stream's place for a client that publishes into it.
//!
//! Nothing runs a publisher source. A client (an RTSP `ANNOUNCE`, an RTMP
//! `publish`, a WHIP `POST`...) takes it through [`crate::Ingest`], which
//! hands the client the sink of a source of its own, and the source's state is
//! `publishing` for as long as the client holds it ([`crate::PublishLease`]).
//! A stream whose file entry names no source at all (go2rtc's
//! `streams: camera1:`) is a stream of one `publisher:` source, MediaMTX's
//! `source: publisher`.
//!
//! Two forms: `publisher:` is the file's (it stays when the client leaves),
//! `publisher:#ingest` is the one [`crate::Ingest`] adds to a stream on its own
//! (for a client that publishes into a stream that has other sources, or into
//! a name no file entry made) and takes away again when the client leaves.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::channel::ProducerSink;
use crate::driver::{BoxFuture, FactoryCtx, SourceDriver, SourceError, SourceFactory};
use crate::error::SpecError;
use crate::spec::SourceSpec;

/// The scheme of a source a client publishes into.
pub const SCHEME: &str = "publisher";

/// The source of a stream whose entry names none: a client publishes into it.
pub const PUBLISHER_SPEC: &str = "publisher:";

/// The source [`crate::Ingest`] adds on its own.
pub const INGEST_SPEC: &str = "publisher:#ingest";

/// The option that marks the source [`crate::Ingest`] added.
const INGEST_FLAG: &str = "ingest";

/// Longest peer address or user name kept for a listing, in characters.
pub const MAX_FIELD_CHARS: usize = 256;

/// Whether `spec` is the `publisher:` source [`crate::Ingest`] added to a
/// stream (not one a file wrote).
pub fn is_ingest_spec(spec: &SourceSpec) -> bool {
    spec.scheme() == SCHEME && spec.flag(INGEST_FLAG)
}

pub(crate) struct PublisherFactory;

impl SourceFactory for PublisherFactory {
    fn schemes(&self) -> &[&'static str] {
        &[SCHEME]
    }

    fn build(&self, spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        if !spec.target().is_empty() {
            return Err(SpecError::Invalid("publisher: takes no address: a client publishes into it".to_owned()));
        }
        if let Some((key, _)) = spec.fragments().find(|(key, _)| *key != INGEST_FLAG) {
            return Err(SpecError::Invalid(format!("publisher: has no option #{key}")));
        }
        Ok(Arc::new(PublisherDriver))
    }
}

/// The driver of a `publisher:` source. It is passive
/// ([`SourceDriver::passive`]): never run, no demand starts it.
#[derive(Debug)]
pub struct PublisherDriver;

impl SourceDriver for PublisherDriver {
    fn passive(&self) -> bool {
        true
    }

    fn run(
        self: Arc<Self>,
        _sink: ProducerSink,
        _cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        // Unreachable through a hub, which never runs a passive source.
        Box::pin(async { Err(SourceError::Unsupported("a client publishes into this source".into())) })
    }
}

/// Who publishes: the protocol, the peer and the user it authenticated as.
/// None of it is a secret; the fields are bounded and on one line, as they
/// come from the peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublisherId {
    /// `rtsp`, `rtmp`, `whip`, `srt`...
    pub protocol: &'static str,
    /// The peer's address, when known.
    pub remote: Option<String>,
    /// The user it authenticated as, when it did.
    pub user: Option<String>,
}

impl PublisherId {
    /// A publisher over `protocol`.
    pub fn new(protocol: &'static str) -> Self {
        Self { protocol, remote: None, user: None }
    }

    /// The same, with the peer's address.
    pub fn with_remote(mut self, remote: impl std::fmt::Display) -> Self {
        self.remote = clean(&remote.to_string());
        self
    }

    /// The same, with the user it authenticated as.
    pub fn with_user(mut self, user: &str) -> Self {
        self.user = clean(user);
        self
    }
}

fn clean(text: &str) -> Option<String> {
    let clean: String = text.chars().take(MAX_FIELD_CHARS).map(|c| if c.is_control() { ' ' } else { c }).collect();
    (!clean.trim().is_empty()).then_some(clean)
}

/// A client holding a `publisher:` source, as its slot keeps it.
#[derive(Debug)]
pub(crate) struct PublisherInfo {
    pub(crate) id: PublisherId,
    /// The source was added by [`crate::Ingest`] ([`INGEST_SPEC`]).
    pub(crate) transient: bool,
    pub(crate) since: Instant,
}

impl PublisherInfo {
    pub(crate) fn snapshot(&self) -> PublisherSnapshot {
        PublisherSnapshot {
            protocol: self.id.protocol,
            remote: self.id.remote.clone(),
            user: self.id.user.clone(),
            transient: self.transient,
            age: self.since.elapsed(),
        }
    }
}

/// The client that publishes into a source, for the stream's listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublisherSnapshot {
    /// `rtsp`, `rtmp`, `whip`, `srt`...
    pub protocol: &'static str,
    /// The peer's address, when known.
    pub remote: Option<String>,
    /// The user it authenticated as, when it did.
    pub user: Option<String>,
    /// The source is one [`crate::Ingest`] added and takes away with the
    /// client, not one of the stream's file entry.
    pub transient: bool,
    /// How long it has held the source.
    pub age: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(raw: &str) -> Result<Arc<dyn SourceDriver>, SpecError> {
        PublisherFactory.build(&SourceSpec::parse(raw).unwrap(), &FactoryCtx::new(std::sync::Weak::new(), "cam"))
    }

    #[test]
    fn the_source_takes_no_address_and_one_option() {
        assert!(build("publisher:").unwrap().passive());
        assert!(build(INGEST_SPEC).is_ok());
        for bad in ["publisher:rtsp://x", "publisher:cam", "publisher:#ingset", "publisher:#ingest#raw"] {
            assert!(matches!(build(bad), Err(SpecError::Invalid(_))), "{bad}");
        }
    }

    #[test]
    fn the_ingest_form_is_told_from_the_files() {
        assert!(is_ingest_spec(&SourceSpec::parse(INGEST_SPEC).unwrap()));
        assert!(!is_ingest_spec(&SourceSpec::parse("publisher:").unwrap()));
        assert!(!is_ingest_spec(&SourceSpec::parse("rtsp://cam/x#ingest").unwrap()));
    }

    #[test]
    fn a_publisher_s_fields_are_bounded_and_on_one_line() {
        let id = PublisherId::new("rtsp").with_remote("203.0.113.9:5000").with_user("a\r\nINF forged");
        assert_eq!(id.user.as_deref(), Some("a  INF forged"));
        let long = PublisherId::new("rtmp").with_user(&"é".repeat(10_000));
        assert_eq!(long.user.map(|u| u.chars().count()), Some(MAX_FIELD_CHARS));
        assert_eq!(PublisherId::new("srt").with_user("  ").user, None);
    }
}
