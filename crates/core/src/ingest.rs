//! Ingest: an external client publishes into a named stream.
//!
//! The core knows no protocol. A protocol server (RTSP `ANNOUNCE`, RTMP
//! `publish`, a WHIP `POST`, an SRT `streamid`...) does four things, in order:
//!
//! 1. reads what the peer sent and builds a [`PublishRequest`] (the protocol's
//!    name, the path the peer named, its address, the [`Credentials`] it gave);
//! 2. [`Ingest::check`]s it: the protocol's [`PublishPolicy`], the
//!    [`Authorizer`], the name rules and the path's [`PathResolver`], with no
//!    side effect, so that a refusal never ends a publication that is running;
//! 3. reads the media's description, and only then [`Ingest::claim`]s the
//!    stream: the [`PublishLease`] it gets holds the stream's `publisher:`
//!    source and the [`ProducerSink`] of it;
//! 4. publishes frames into the lease's sink until [`PublishLease::closed`]
//!    says it is over (another client replaced it, an operator kicked it, the
//!    stream was removed) or it drops the lease.
//!
//! [`Ingest::open`] is steps 2 and 3 in one, for a protocol that has the media's
//! description with the request.
//!
//! **What the lease is.** Each client gets a source of its own in the stream
//! (a slot with its own channel, counters and cached group of pictures), put
//! where the stream's `publisher:` source was; the stream's readers move onto
//! it from its first keyframe on the same timeline, as for any source that is
//! swapped. When the client leaves, the source is swapped for an idle one, and
//! a reader of it is told ([`crate::SubEnd::Closed`]) unless the stream has
//! another source to take it on. A stream with no `publisher:` source gets one
//! for the client ([`crate::publisher::INGEST_SPEC`]), placed after its own
//! sources and taken away when the client leaves; under [`PublishPolicy::Any`] a
//! stream that does not exist is made for the client and removed with it.
//!
//! **Bounds.** Every publication holds one of [`IngestConfig::max_publishers`]
//! and one of its address's [`IngestConfig::max_per_address`]; a stream made by
//! a client counts in the hub's `max_streams`; a name the client chooses is
//! checked before any of it ([`validate_publish_name`]).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::authz::{Action, AuthRequest, Authorizer, StaticAuthorizer, Verdict};
use crate::channel::ProducerSink;
use crate::hub::Hub;
use crate::ingest_lease::{CloseReason, Held, PublishLease};
use crate::ingest_names::{ByName, PathResolver, PublishPolicy, RESERVED_PREFIX, validate_publish_name};
use crate::ingest_types::{Admission, IngestConfig, PublishRefusal, PublishRequest, refusal_of};
use crate::per_ip::{self, PerIpLimit};
use crate::publisher::{INGEST_SPEC, PublisherDriver, PublisherId, PublisherInfo, PublisherSnapshot};
use crate::slot::Slot;
use crate::spec::SourceSpec;
use crate::stream::{Source, Stream};

/// The registry of publications of one hub. One per hub; every protocol that
/// takes publishers holds the same one.
pub struct Ingest {
    hub: Arc<Hub>,
    config: IngestConfig,
    authorizer: Arc<dyn Authorizer>,
    resolver: Arc<dyn PathResolver>,
    per_address: PerIpLimit,
    held: Mutex<HashMap<String, Arc<Held>>>,
    generations: AtomicU64,
}

impl std::fmt::Debug for Ingest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ingest").field("publishers", &self.len()).field("config", &self.config).finish()
    }
}

/// Builds an [`Ingest`].
pub struct IngestBuilder {
    hub: Arc<Hub>,
    config: IngestConfig,
    authorizer: Arc<dyn Authorizer>,
    resolver: Arc<dyn PathResolver>,
}

impl IngestBuilder {
    /// The limits and policies.
    pub fn config(mut self, config: IngestConfig) -> Self {
        self.config = config;
        self
    }

    /// Who may publish (default: [`StaticAuthorizer::new`], nobody).
    pub fn authorizer(mut self, authorizer: Arc<dyn Authorizer>) -> Self {
        self.authorizer = authorizer;
        self
    }

    /// How a path becomes a stream (default: [`ByName`]).
    pub fn resolver(mut self, resolver: Arc<dyn PathResolver>) -> Self {
        self.resolver = resolver;
        self
    }

    /// The registry.
    pub fn build(self) -> Arc<Ingest> {
        let per_address = PerIpLimit::new(self.config.max_per_address);
        Arc::new(Ingest {
            hub: self.hub,
            config: self.config,
            authorizer: self.authorizer,
            resolver: self.resolver,
            per_address,
            held: Mutex::new(HashMap::new()),
            generations: AtomicU64::new(1),
        })
    }
}

impl Ingest {
    /// A registry for `hub`: nothing may publish until a policy and an
    /// authorizer say so.
    pub fn builder(hub: Arc<Hub>) -> IngestBuilder {
        IngestBuilder {
            hub,
            config: IngestConfig::default(),
            authorizer: Arc::new(StaticAuthorizer::new()),
            resolver: Arc::new(ByName),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Arc<Held>>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `protocol` may do.
    pub fn policy(&self, protocol: &str) -> PublishPolicy {
        self.config.policy(protocol)
    }

    /// The configuration.
    pub fn config(&self) -> &IngestConfig {
        &self.config
    }

    /// The authorizer, for a protocol that verifies a Digest response itself
    /// ([`Authorizer::secret`]).
    pub fn authorizer(&self) -> &Arc<dyn Authorizer> {
        &self.authorizer
    }

    /// Publications going on.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether none is.
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// The publications going on, with the stream each holds, by stream name.
    pub fn publishers(&self) -> Vec<(String, PublisherSnapshot)> {
        let mut all: Vec<(String, PublisherSnapshot)> =
            self.lock().values().map(|held| (held.stream.clone(), held.snapshot())).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    /// Ends the publication into `stream` ([`CloseReason::Kicked`]): its
    /// client sees [`PublishLease::closed`] and goes. Whether there was one.
    pub fn kick(&self, stream: &str) -> bool {
        let held = self.lock().get(stream).cloned();
        match held {
            Some(held) => {
                held.end(CloseReason::Kicked);
                true
            }
            None => false,
        }
    }

    /// Whether `request` may publish, and into which stream. No side effect:
    /// nothing is claimed, created or ended.
    pub fn check(&self, request: &PublishRequest<'_>) -> Result<Admission, PublishRefusal> {
        let policy = self.config.policy(request.protocol);
        if policy == PublishPolicy::Off {
            return Err(PublishRefusal::Disabled);
        }
        // Before the name is looked at, so that what the peer is not allowed
        // to know (which streams exist) is not told to it.
        let user = match self.authorizer.authorize(&AuthRequest {
            action: Action::Publish,
            protocol: request.protocol,
            path: request.path,
            peer: request.peer,
            credentials: request.credentials,
        }) {
            Verdict::Allow { user } => user,
            Verdict::NeedCredentials => return Err(PublishRefusal::NeedCredentials),
            Verdict::BadCredentials => return Err(PublishRefusal::BadCredentials),
            Verdict::Forbidden => return Err(PublishRefusal::Forbidden),
        };
        let resolved = self.resolver.resolve(request.path).ok_or(PublishRefusal::NoSuchStream)?;
        // A stream that exists keeps the name it was declared with (`front
        // door`, `yard/sub`), as go2rtc's `?dst=` takes it; a name the client
        // chooses, and the reserved namespace, are held to the publisher's rule.
        if resolved.stream.starts_with(RESERVED_PREFIX) || self.hub.get(&resolved.stream).is_none() {
            validate_publish_name(&resolved.stream).map_err(PublishRefusal::BadName)?;
        }
        if policy == PublishPolicy::Streams && self.hub.get(&resolved.stream).is_none() {
            return Err(PublishRefusal::NoSuchStream);
        }
        Ok(Admission {
            protocol: request.protocol,
            peer: request.peer,
            stream: resolved.stream,
            sources: resolved.sources,
            policy,
            user,
        })
    }

    /// [`Self::check`] and [`Self::claim`] in one.
    pub fn open(self: &Arc<Self>, request: &PublishRequest<'_>) -> Result<PublishLease, PublishRefusal> {
        self.claim(self.check(request)?)
    }

    /// Takes the stream `admission` names for its client: the current
    /// publisher, if any, is replaced ([`IngestConfig::override_publisher`])
    /// and its lease closes.
    pub fn claim(self: &Arc<Self>, admission: Admission) -> Result<PublishLease, PublishRefusal> {
        let Admission { protocol, peer, stream: name, sources: template, policy, user } = admission;
        let mut registry = self.lock();
        let current = registry.get(&name).cloned();
        match &current {
            Some(_) if !self.config.override_publisher => return Err(PublishRefusal::AlreadyPublishing),
            None if registry.len() >= self.config.max_publishers => return Err(PublishRefusal::TooManyPublishers),
            _ => {}
        }
        // A client that replaces its own address's publisher takes its place
        // over: it adds none, and a camera that reconnects before its dead
        // session is noticed is not refused for the one it replaces.
        let inherits = current.as_ref().is_some_and(|current| current.address == per_ip::group(peer.ip()));
        let fresh = if inherits {
            None
        } else {
            Some(self.per_address.try_acquire(peer.ip()).ok_or(PublishRefusal::TooManyFromAddress)?)
        };
        let (stream, created) = match self.hub.get(&name) {
            Some(stream) => (stream, false),
            None if policy == PublishPolicy::Any => {
                let mut sources = template;
                sources.push(INGEST_SPEC.to_owned());
                (self.hub.upsert(&name, &sources).map_err(refusal_of)?, true)
            }
            None => return Err(PublishRefusal::NoSuchStream),
        };
        let claimed = self.take_source(&stream, &name, protocol, peer, user, current.as_deref());
        let (slot, mut held) = match claimed {
            Ok(taken) => taken,
            Err(refusal) => {
                if created {
                    self.hub.remove_stream(&stream);
                }
                return Err(refusal);
            }
        };
        held.made = if created {
            Some(stream.persistent_specs())
        } else {
            current.as_ref().and_then(|current| current.made.clone())
        };
        held.place = Mutex::new(fresh.or_else(|| current.as_ref().and_then(|current| current.give_place())));
        let held = Arc::new(held);
        registry.insert(name.clone(), held.clone());
        drop(registry);
        tracing::info!(
            stream = name.as_str(),
            protocol,
            remote = held.id.remote.as_deref().unwrap_or("-"),
            user = held.id.user.as_deref().unwrap_or("-"),
            replaced = current.is_some(),
            created,
            "publisher took the stream"
        );
        let sink = ProducerSink::new(slot.channel.clone());
        Ok(PublishLease { ingest: self.clone(), held, slot, stream, sink })
    }

    /// Puts a new source of its own, held by the client, in the place of the
    /// stream's passive one (or after its sources when it has none), ending
    /// `current`, the client that held it, before the swap so that it learns
    /// why.
    fn take_source(
        &self,
        stream: &Arc<Stream>,
        name: &str,
        protocol: &'static str,
        peer: SocketAddr,
        user: Option<String>,
        current: Option<&Held>,
    ) -> Result<(Arc<Slot>, Held), PublishRefusal> {
        if stream.is_closed() {
            return Err(PublishRefusal::NoSuchStream);
        }
        let listed = stream.sources();
        let place = listed.iter().position(|source| matches!(source, Source::Slot(slot) if slot.passive()));
        let (spec, driver) = match place.and_then(|at| listed.get(at)) {
            Some(Source::Slot(old)) => (old.spec.clone(), old.driver()),
            _ => {
                if listed.len() >= self.hub.limits().max_sources_per_stream {
                    return Err(PublishRefusal::TooManySources);
                }
                let spec = SourceSpec::parse(INGEST_SPEC).map_err(|_| PublishRefusal::Unavailable)?;
                (spec, Arc::new(PublisherDriver) as Arc<dyn crate::driver::SourceDriver>)
            }
        };
        let transient = crate::publisher::is_ingest_spec(&spec);
        let id = {
            let id = PublisherId::new(protocol).with_remote(peer);
            match &user {
                Some(user) => id.with_user(user),
                None => id,
            }
        };
        let slot = Slot::new(spec, driver, self.hub.limits_cell(), self.hub.epoch());
        slot.begin_publishing(PublisherInfo { id: id.clone(), transient, since: Instant::now() });
        let mut next = listed.to_vec();
        match place.and_then(|at| next.get_mut(at)) {
            Some(held) => *held = Source::Slot(slot.clone()),
            None => next.push(Source::Slot(slot.clone())),
        }
        if let Some(current) = current {
            current.end(CloseReason::Overridden);
        }
        stream.replace_sources(next);
        let held = Held {
            generation: self.generations.fetch_add(1, Ordering::Relaxed),
            stream: name.to_owned(),
            id,
            since: Instant::now(),
            transient,
            made: None,
            address: per_ip::group(peer.ip()),
            place: Mutex::new(None),
            cancel: CancellationToken::new(),
            reason: OnceLock::new(),
        };
        Ok((slot, held))
    }

    /// A lease was dropped. A stream the registry made, whose entry nobody
    /// set since, goes with it; otherwise the client's source goes (a
    /// transient one, with its stream when it was the stream's only one) or is
    /// swapped for an idle one (a stream's own `publisher:`). Its readers are
    /// told.
    pub(crate) fn release(&self, held: &Held, slot: &Arc<Slot>, stream: &Arc<Stream>) {
        let mut registry = self.lock();
        let ours = registry.get(&held.stream).is_some_and(|current| current.generation == held.generation);
        if !ours {
            // Replaced: the newcomer's claim already swapped the sources.
            return;
        }
        registry.remove(&held.stream);
        held.end(CloseReason::Removed);
        let listed = stream.sources();
        let listed_still = listed.iter().any(|source| matches!(source, Source::Slot(s) if Arc::ptr_eq(s, slot)));
        if stream.is_closed() || !listed_still {
            return;
        }
        if held.made.as_ref().is_some_and(|made| *made == stream.persistent_specs()) {
            self.hub.remove_stream(stream);
        } else if held.transient {
            let rest: Vec<Source> = listed
                .iter()
                .filter(|source| !matches!(source, Source::Slot(s) if Arc::ptr_eq(s, slot)))
                .cloned()
                .collect();
            if rest.is_empty() {
                self.hub.remove_stream(stream);
            } else {
                stream.replace_sources(rest);
            }
        } else {
            let idle = Slot::new(slot.spec.clone(), slot.driver(), self.hub.limits_cell(), self.hub.epoch());
            let next: Vec<Source> = listed
                .iter()
                .map(|source| match source {
                    Source::Slot(s) if Arc::ptr_eq(s, slot) => Source::Slot(idle.clone()),
                    other => other.clone(),
                })
                .collect();
            stream.replace_sources(next);
        }
        drop(registry);
        tracing::info!(stream = held.stream.as_str(), protocol = held.id.protocol, "publisher left the stream");
    }
}
