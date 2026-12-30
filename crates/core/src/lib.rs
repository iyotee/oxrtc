//! Media core of oxrtc.
//!
//! Everything a protocol needs to exchange media, and nothing that touches the
//! network. A [`Hub`] holds named [`Stream`]s; a stream holds an ordered list of
//! sources, each described by a [`SourceSpec`] and run by a [`SourceDriver`]
//! that a protocol crate registers in [`Drivers`]. Consumers [`Stream::subscribe`]
//! with a [`Want`] (which media, which codecs) and receive [`Event`]s.
//!
//! Three properties hold everywhere in this crate, and the tests pin them:
//!
//! - **Nothing is unbounded.** Every queue, cache and list has a limit taken from
//!   [`Limits`]; a consumer has a queue of its own, bounded in bytes and in time
//!   by its [`ConsumerClass`]; one that falls behind it loses frames and resumes
//!   at a keyframe, it never makes the producer wait or memory grow.
//! - **Sources run on demand.** A source is started by its first consumer (or a
//!   [`Preload`]) and stopped a grace period after its last one leaves; it is
//!   restarted with exponential backoff and jitter when it fails or stalls.
//! - **Input from a driver is validated.** A frame whose length prefixes do not
//!   add up is refused, not forwarded to a decoder.
#![forbid(unsafe_code)]

pub mod aac;
pub mod accounts;
pub mod auth;
pub mod authz;
pub mod backoff;
pub mod bits;
pub mod cadence;
pub mod carry;
mod channel;
pub mod children;
pub mod codec_params;
mod codec_params_check;
pub mod demand_events;
pub mod derived;
pub mod driver;
pub mod error;
pub mod eviction;
pub mod frame;
pub mod gap;
mod gap_force;
pub mod gate;
pub mod h264_transcode;
pub mod h265;
pub mod h265_receiver;
pub mod host_memory;
pub mod hub;
pub mod info;
pub mod ingest;
pub mod ingest_lease;
pub mod ingest_names;
pub mod ingest_types;
pub mod jpeg;
mod keyframe_lateness;
pub mod keyframe_request;
pub mod limits;
pub mod local;
pub mod media;
pub mod memory;
pub mod panics;
pub mod paths;
pub mod peer;
#[cfg(any(test, feature = "testing"))]
pub mod peer_testing;
pub mod per_ip;
pub mod picture_rate;
/// The `prof_span!` macro the profiler reads (F21D1): see [`prof`].
pub mod prof;
pub mod publisher;
pub mod push;
mod push_registry;
mod push_task;
pub mod queue;
pub mod rate;
pub mod raw_video;
pub mod refusals;
mod reselect;
mod retry;
mod route;
pub mod secret_values;
pub mod secrets;
pub mod sei;
mod select;
pub mod silent;
mod slot;
pub mod spec;
pub mod spec_options;
pub mod stream;
pub mod subscription;
pub mod talk;
mod talk_convert;
mod talk_handle;
pub mod talk_line;
mod talk_open;
mod talk_seat;
mod talk_task;
#[cfg(any(test, feature = "testing"))]
pub mod talk_testing;
pub mod tasks;
pub mod timeline;
pub mod token_store;
pub mod tts;
pub mod video_fallback;
pub mod video_receiver;
pub mod want;

pub use accounts::{Holding, StreamMemory};
pub use authz::{Action, AuthRequest, Authorizer, Credential, Credentials, Secret, StaticAuthorizer, Verdict};
pub use carry::Carry;
pub use channel::ProducerSink;
pub use demand_events::{DemandObserver, UndemandReason};
pub use driver::{BoxFuture, Declared, Drivers, FactoryCtx, MAX_CHILD_DEPTH, SourceDriver, SourceError, SourceFactory};
pub use error::{FrameError, HubError, PublishError, SpecError, SubEnd, SubscribeError, WantError};
pub use eviction::Unheard;
pub use frame::Frame;
pub use gap::{
    ForcedGap, GapCause, GapConfig, GapError, GapFile, GapForce, GapFrame, GapMaker, GapRequest, GapResolver, GapRun,
    GapText, MAX_FORCE, NoGapMaker, Shape,
};
pub use gate::{GateCtx, GatePolicy, SourceGate, Verdict as GateVerdict};
pub use hub::Hub;
pub use info::{ConsumerSnapshot, SourceDetail, SourceSnapshot, SourceState, StreamSnapshot, UdpDetail};
pub use ingest::{Ingest, IngestBuilder};
pub use ingest_lease::{CloseReason, PublishLease};
pub use ingest_names::{
    ByName, NameRefusal, PathResolver, PublishPolicy, RESERVED_PREFIX, Resolved, validate_publish_name,
};
pub use ingest_types::{Admission, IngestConfig, PublishRefusal, PublishRequest};
pub use keyframe_request::KeyframeRequests;
pub use limits::{LIVE_LIMITS, Limits, LimitsCell};
pub use media::{ClockRule, Codec, CodecParams, G726Packing, MediaKind, ParamsError, Subsampling, TrackInfo};
pub use peer::{
    AddressFilters, DEFAULT_MAX_PULL_SESSIONS, DataChannelMessage, IcePolicy, IceServer, LocalCandidate,
    LocalCandidates, MAX_CANDIDATES_PER_MESSAGE, MAX_CANDIDATES_PER_SESSION, MAX_SDP_BYTES, PeerConfig, PeerConnector,
    PeerDataChannel, PeerDirection, PeerError, PeerMedia, PeerSession, PeerStats, PeerTimeouts,
};
pub use per_ip::{PerIpLimit, PerIpPermit};
pub use publisher::{PublisherDriver, PublisherId, PublisherSnapshot};
pub use push::{PushDriver, PushError, PushLimits, PushOrigin, PushRefusal, PushSession, PushSnapshot, PushState};
pub use queue::{ConsumerClass, QUEUE_QUERY_KEY, QueueBudget};
pub use refusals::Refusals;
pub use secrets::{scrub, secrets_of};
pub use select::{MAX_ALIAS_DEPTH, MAX_ALIAS_VISITS, MAX_CANDIDATES};
pub use silent::{SilentEntry, SilentLedger};
pub use spec::SourceSpec;
pub use spec_options::{Fingerprint, MediaFilter, SourceHeader};
pub use stream::{ConsumerTag, Preload, START_QUERY_KEY, Start, Stream};
pub use subscription::{Event, Subscription};
pub use talk::{
    ConverterStats, TalkAdapter, TalkConverter, TalkError, TalkFormat, TalkFrame, TalkKind, TalkLimits, TalkOpen,
    TalkSendError, TalkTakeover, TalkWant, Talker,
};
pub use talk_handle::{TalkHandle, TalkStats};
pub use talk_line::{LineStats, TalkLine, TalkReceiver};
pub use talk_open::{TalkProbe, TalkSource};
pub use token_store::{MemoryTokenStore, TokenStore, TokenStoreError};
pub use tokio_util::sync::CancellationToken;
pub use want::{MediaWant, PREFERENCE, Want};
