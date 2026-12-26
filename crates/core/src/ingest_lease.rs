//! One publication: the hold a client has on a stream ([`PublishLease`]) and
//! why it ended ([`CloseReason`]).

use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use thiserror::Error;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::channel::ProducerSink;
use crate::ingest::Ingest;
use crate::per_ip::PerIpPermit;
use crate::publisher::{PublisherId, PublisherSnapshot};
use crate::slot::Slot;
use crate::spec::SourceSpec;
use crate::stream::Stream;

/// Why a publication ended before its client dropped the lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CloseReason {
    /// Another client published into the stream and replaced this one.
    #[error("replaced by another publisher")]
    Overridden,
    /// An operator ended it ([`Ingest::kick`]).
    #[error("kicked")]
    Kicked,
    /// The stream was removed, or its sources were replaced without this one.
    #[error("the stream was removed")]
    Removed,
}

/// One publication that is going on.
pub(crate) struct Held {
    pub(crate) generation: u64,
    pub(crate) stream: String,
    pub(crate) id: PublisherId,
    pub(crate) since: Instant,
    /// The client's source was added for it and goes with it.
    pub(crate) transient: bool,
    /// For a stream the registry made for a client: the sources it was made
    /// with, besides the client's. While the stream's entry is still that, the
    /// stream goes with its publisher.
    pub(crate) made: Option<Vec<SourceSpec>>,
    /// The address group the publication is counted in.
    pub(crate) address: IpAddr,
    /// Its place in that count, until a newcomer of the same group takes it
    /// over ([`Held::give_place`]).
    pub(crate) place: Mutex<Option<PerIpPermit>>,
    pub(crate) cancel: CancellationToken,
    pub(crate) reason: OnceLock<CloseReason>,
}

impl Held {
    /// Ends it, for `reason`, unless it already ended.
    pub(crate) fn end(&self, reason: CloseReason) {
        let _ = self.reason.set(reason);
        self.cancel.cancel();
    }

    /// Its place among its address's publications, once.
    pub(crate) fn give_place(&self) -> Option<PerIpPermit> {
        self.place.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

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

/// A client's hold on a stream. Dropping it ends the publication: the
/// stream's source of this client goes and its readers are told.
pub struct PublishLease {
    pub(crate) ingest: Arc<Ingest>,
    pub(crate) held: Arc<Held>,
    pub(crate) slot: Arc<Slot>,
    pub(crate) stream: Arc<Stream>,
    pub(crate) sink: ProducerSink,
}

impl std::fmt::Debug for PublishLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublishLease").field("stream", &self.held.stream).field("id", &self.held.id).finish()
    }
}

impl PublishLease {
    /// Where the client's tracks and frames go.
    pub fn sink(&self) -> &ProducerSink {
        &self.sink
    }

    /// The stream it publishes into.
    pub fn stream_name(&self) -> &str {
        &self.held.stream
    }

    /// Who publishes.
    pub fn id(&self) -> &PublisherId {
        &self.held.id
    }

    /// Whether the publication is over: the lease was ended
    /// ([`CloseReason`]), or its stream no longer holds its source.
    pub fn is_closed(&self) -> bool {
        self.held.cancel.is_cancelled() || self.slot.is_retired() || self.stream.is_closed()
    }

    /// Why it ended, once it did.
    pub fn close_reason(&self) -> Option<CloseReason> {
        match self.held.reason.get() {
            Some(reason) => Some(*reason),
            None if self.slot.is_retired() || self.stream.is_closed() => Some(CloseReason::Removed),
            None => None,
        }
    }

    /// Resolves when the publication is over, with why. The protocol's session
    /// selects on it beside its reads and ends its connection.
    pub async fn closed(&self) -> CloseReason {
        self.closed_owned().await
    }

    /// [`Self::closed`] as a future that holds no borrow of the lease: for a
    /// protocol whose connection keeps the lease in a state it also reads
    /// while it waits. It holds the lease's shares of the stream, not the
    /// lease: dropping the lease still ends the publication.
    pub fn closed_owned(&self) -> impl std::future::Future<Output = CloseReason> + Send + 'static {
        let (held, slot, stream) = (self.held.clone(), self.slot.clone(), self.stream.clone());
        async move {
            let retired = slot.retired_token();
            let removed = stream.closed_token();
            tokio::select! {
                () = held.cancel.cancelled() => {}
                () = retired.cancelled() => {}
                () = removed.cancelled() => {}
            }
            held.reason.get().copied().unwrap_or(CloseReason::Removed)
        }
    }
}

impl Drop for PublishLease {
    fn drop(&mut self) {
        self.ingest.release(&self.held, &self.slot, &self.stream);
    }
}
