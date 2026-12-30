//! A named stream: an ordered list of sources and the consumers reading them.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, Weak};

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::error::SubscribeError;
use crate::eviction::{self, Unheard};
use crate::hub::Hub;
use crate::info::{ConsumerSnapshot, SourceSnapshot, SourceState, StreamSnapshot};
use crate::limits::LimitsCell;
use crate::local::Alias;
use crate::media::MediaKind;
use crate::queue::ConsumerClass;
use crate::select::{self, Pick};
use crate::slot::Slot;
use crate::spec::SourceSpec;
use crate::subscription::Subscription;
use crate::talk_seat::TalkInfo;
use crate::want::Want;

/// Who a consumer is, for the stream's listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerTag {
    /// `webrtc`, `rtsp`, `preload`, `internal`...
    pub kind: String,
    /// The peer's address, if known.
    pub remote: Option<String>,
    /// Which queue budget it reads with ([`Limits::queue_budget`]).
    pub class: ConsumerClass,
    /// The `User-Agent` its request carried, cleaned ([`Self::with_user_agent`]).
    pub user_agent: Option<String>,
    /// Where its media starts ([`Start`]).
    pub start: Start,
    /// Whether its queue draws from the hub's output memory budget too
    /// ([`crate::memory`]): a reader that writes over HTTP or a WebSocket.
    pub pooled: bool,
    /// Whether it feeds an `ffmpeg:` transcode (the RTSP server's reader of
    /// one: its query says `source=ffmpeg:`): it is never given a stream's own
    /// transcode of itself (an `ffmpeg:` source of a stream that reads that
    /// stream, Home Assistant's `ffmpeg:<camera>#audio=opus`), so a transcode
    /// reads the stream's other sources and never itself or another such.
    pub feeds_transcode: bool,
    /// Whether a stream that is at its consumer cap may let this consumer go
    /// for a newcomer from an address that holds fewer ([`Self::evictable`]):
    /// a reader that can stop reading without the stream knowing (an RTSP
    /// client), and ends when its [`crate::Subscription::eviction`] fires.
    pub evictable: bool,
    /// A consumer whose peer has not been heard from may be let go by a full
    /// stream ([`Self::until_heard`]).
    pub unheard: Option<Unheard>,
    /// For a consumer this server sends to (a push): the protocol and the
    /// destination's redacted URL ([`Self::with_destination`]).
    pub destination: Option<(String, String)>,
}

/// Where a new consumer's media starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Start {
    /// At the cached group of pictures' keyframe: a picture at once, the
    /// consumer up to one group behind the live edge (every egress's
    /// default).
    #[default]
    Cached,
    /// At the first keyframe that comes after it subscribed, as go2rtc
    /// starts every consumer: up to one group of pictures of waiting, then
    /// the live edge (`start=next` on `stream.mp4`, `frame.mp4` and
    /// `/api/ws`, M5 item D). A source change later resumes from the new
    /// source's cache as for any consumer.
    NextKeyframe,
}

/// The query key a reader names its start with (`?src=cam&start=next`), an
/// oxrtc key that go2rtc ignores (it always starts at the next keyframe).
pub const START_QUERY_KEY: &str = "start";

impl Start {
    /// Its value in a query.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cached => "cache",
            Self::NextKeyframe => "next",
        }
    }

    /// The start `start=` names in a query (with or without its `?`), `None`
    /// when the query does not say: `cache` or `next`, every value given the
    /// same; anything else is refused rather than read as the default.
    pub fn from_query(query: &str) -> Result<Option<Self>, String> {
        let mut named = None;
        for pair in query.trim_start_matches('?').split('&') {
            let Some(value) = pair.strip_prefix(START_QUERY_KEY).and_then(|rest| rest.strip_prefix('=')) else {
                continue;
            };
            let start = match value {
                "cache" => Self::Cached,
                "next" => Self::NextKeyframe,
                _ => return Err("invalid start (cache or next)".to_owned()),
            };
            if named.is_some_and(|earlier| earlier != start) {
                return Err("invalid start (cache or next, once)".to_owned());
            }
            named = Some(start);
        }
        Ok(named)
    }
}

/// Longest `User-Agent` kept for a consumer's listing, in characters.
pub const MAX_USER_AGENT_CHARS: usize = 256;

impl ConsumerTag {
    /// A live consumer of this kind.
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            remote: None,
            class: ConsumerClass::Live,
            user_agent: None,
            start: Start::Cached,
            pooled: false,
            feeds_transcode: false,
            evictable: false,
            unheard: None,
            destination: None,
        }
    }

    /// The same, a consumer this server pushes to `destination` over
    /// `protocol`, listed with both (the URL redacted).
    pub fn with_destination(mut self, protocol: &str, destination: &SourceSpec) -> Self {
        self.destination = Some((protocol.to_owned(), destination.redacted()));
        self
    }

    /// The same, a consumer that ends on [`crate::Subscription::eviction`] and whose place a full stream may give
    /// to any newcomer while its peer is still waited for ([`Unheard`]).
    pub fn until_heard(mut self, unheard: Unheard) -> Self {
        self.unheard = Some(unheard);
        self
    }

    /// The same, a consumer that ends on [`crate::Subscription::eviction`] and may be let go when the stream is at
    /// `max_consumers_per_stream` and a newcomer's address holds fewer consumers than the address that holds the
    /// most of them (X01: sixty-four RTSP readers that never read, from one address, held every place of the
    /// stream, and the next viewer and reader were refused).
    pub fn evictable(mut self) -> Self {
        self.evictable = true;
        self
    }

    /// The same, feeding an `ffmpeg:` transcode ([`Self::feeds_transcode`]).
    pub fn feeding_a_transcode(mut self) -> Self {
        self.feeds_transcode = true;
        self
    }

    /// The same, named by the `User-Agent` of its request, as go2rtc lists
    /// it (openIVR names its WHEP sessions so). Sent by the client, so kept
    /// to [`MAX_USER_AGENT_CHARS`] characters, control characters replaced;
    /// an empty one is none.
    pub fn with_user_agent(mut self, agent: &str) -> Self {
        let clean: String =
            agent.chars().take(MAX_USER_AGENT_CHARS).map(|c| if c.is_control() { ' ' } else { c }).collect();
        self.user_agent = (!clean.trim().is_empty()).then_some(clean);
        self
    }

    /// The same, its queue drawing from the hub's output memory budget.
    pub fn pooled(mut self) -> Self {
        self.pooled = true;
        self
    }

    /// The same, its media starting at `start`.
    pub fn with_start(mut self, start: Start) -> Self {
        self.start = start;
        self
    }

    /// The same, reading with the budget of `class`.
    pub fn with_class(mut self, class: ConsumerClass) -> Self {
        self.class = class;
        self
    }

    /// The same, with the peer's address.
    pub fn with_remote(mut self, remote: impl Into<String>) -> Self {
        self.remote = Some(remote.into());
        self
    }
}

/// Counters of one consumer.
#[derive(Debug, Default)]
pub(crate) struct ConsumerStats {
    pub(crate) frames: AtomicU64,
    pub(crate) bytes: AtomicU64,
    pub(crate) dropped: AtomicU64,
}

pub(crate) struct ConsumerEntry {
    id: u64,
    pub(crate) tag: ConsumerTag,
    stats: Arc<ConsumerStats>,
    pub(crate) talk: Option<Arc<TalkInfo>>,
    /// Cancelled when the stream lets this consumer go for a newcomer.
    pub(crate) evict: CancellationToken,
}

/// One source of a stream: run by its driver, or an alias read through the
/// stream it names ([`crate::local`]).
#[derive(Clone)]
pub(crate) enum Source {
    Slot(Arc<Slot>),
    Alias { spec: SourceSpec, alias: Alias },
}

impl Source {
    fn spec(&self) -> &SourceSpec {
        match self {
            Self::Slot(slot) => &slot.spec,
            Self::Alias { spec, .. } => spec,
        }
    }
}

/// A named stream.
pub struct Stream {
    name: String,
    /// The current list: replaced as a whole by [`Stream::replace_sources`],
    /// never edited, so a reader keeps the list it took.
    sources: RwLock<Arc<Vec<Source>>>,
    hub: Weak<Hub>,
    consumers: Mutex<Vec<ConsumerEntry>>,
    next_consumer: AtomicU64,
    pub(crate) closed: CancellationToken,
    pub(crate) limits: LimitsCell,
    /// The streams made from this one ([`crate::derived`]), closed with it.
    pub(crate) derived: crate::derived::Derived,
}

impl std::fmt::Debug for Stream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stream").field("name", &self.name).field("sources", &self.sources().len()).finish()
    }
}

/// A consumer's place in the stream's listing; removed on drop.
pub(crate) struct Registration {
    stream: Arc<Stream>,
    pub(crate) id: u64,
    pub(crate) stats: Arc<ConsumerStats>,
    /// Cancelled when the stream lets this consumer go.
    pub(crate) evicted: CancellationToken,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.stream.consumers_lock().retain(|c| c.id != self.id);
    }
}

/// Keeps a stream's sources running without reading them, so that the next
/// consumer starts at once (go2rtc's `preload`). Dropping it releases them.
pub struct Preload {
    _picks: Vec<Pick>,
    _registration: Registration,
}

impl Stream {
    pub(crate) fn new(name: String, sources: Vec<Source>, limits: LimitsCell, hub: Weak<Hub>) -> Arc<Self> {
        Arc::new(Self {
            name,
            sources: RwLock::new(Arc::new(sources)),
            hub,
            consumers: Mutex::new(Vec::new()),
            next_consumer: AtomicU64::new(1),
            closed: CancellationToken::new(),
            limits,
            derived: crate::derived::Derived::default(),
        })
    }

    /// The stream's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether every source of the stream reads this server itself (another
    /// stream, a relay over the loopback, a transcode of one of its streams,
    /// [`crate::SourceDriver::local`]): a stream made from others, with no
    /// camera of its own. What records every stream leaves it out (F19).
    pub fn reads_only_this_server(&self) -> bool {
        let sources = self.sources();
        !sources.is_empty()
            && sources.iter().all(|source| match source {
                Source::Slot(slot) => slot.is_local(),
                Source::Alias { .. } => true,
            })
    }

    /// Resizes the keyframe cache of every source of this stream and of the
    /// streams derived from it ([`crate::Hub::set_limits`]).
    pub(crate) fn set_gop_cache_bytes(&self, bytes: usize) {
        for source in self.sources().iter() {
            if let Source::Slot(slot) = source {
                slot.channel.set_gop_cache_bytes(bytes);
            }
        }
        for derived in self.derived.all() {
            derived.set_gop_cache_bytes(bytes);
        }
    }

    /// Asks the sources that are running for a keyframe, for a consumer whose
    /// picture broke or started late and whose cached group of pictures cannot
    /// be replayed ([`crate::keyframe_request`]); how many sources took it.
    pub fn request_keyframe(&self) -> usize {
        let sources = self.sources();
        let slots = sources.iter().filter_map(|source| match source {
            Source::Slot(slot) => Some(slot),
            _ => None,
        });
        slots.map(|slot| slot.channel.keyframe_signal.request()).count()
    }

    /// How late the keyframes of its sources' pictures came, the latest of
    /// them; zero for a source that is not running.
    pub(crate) fn keyframe_lateness(&self) -> std::time::Duration {
        self.sources()
            .iter()
            .filter_map(|source| match source {
                Source::Slot(slot) => Some(slot.channel.keyframe_lateness()),
                _ => None,
            })
            .max()
            .unwrap_or_default()
    }

    /// The stream `name` of the same hub.
    pub(crate) fn sibling(&self, name: &str) -> Option<Arc<Stream>> {
        self.hub.upgrade().and_then(|hub| hub.get(name))
    }

    /// Its sources, in order, as they are now.
    pub fn specs(&self) -> impl Iterator<Item = SourceSpec> + use<> {
        self.sources().iter().map(|source| source.spec().clone()).collect::<Vec<_>>().into_iter()
    }

    /// The specs of the sources that belong to the stream's own entry, in
    /// order: [`Self::specs`] without the `publisher:` that [`crate::Ingest`]
    /// added for a client that publishes ([`crate::publisher::is_ingest_spec`]).
    pub fn persistent_specs(&self) -> Vec<SourceSpec> {
        self.specs().filter(|spec| !crate::publisher::is_ingest_spec(spec)).collect()
    }

    /// The list of sources as it is now: a later [`Self::replace_sources`]
    /// leaves the one returned as it was.
    pub(crate) fn sources(&self) -> Arc<Vec<Source>> {
        self.sources.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Puts `next` in the place of the stream's sources, in place: the
    /// stream, its readers and its derived streams stay. A source of the old
    /// list that `next` does not hold is stopped for good ([`Slot::shutdown`]),
    /// which is what makes each reader that was reading it resolve its media
    /// again against `next` and go on from the new source's next keyframe
    /// (`crate::route`, `crate::subscription`). Returns how many sources were
    /// stopped.
    pub(crate) fn replace_sources(&self, next: Vec<Source>) -> usize {
        let next = Arc::new(next);
        let previous =
            std::mem::replace(&mut *self.sources.write().unwrap_or_else(PoisonError::into_inner), next.clone());
        // A source that is new takes its readers' clock on from where the
        // sources it replaces had brought it: their dates go on, never back.
        let mut highs: Vec<(MediaKind, u32, i64)> = Vec::new();
        for source in previous.iter() {
            if let Source::Slot(slot) = source {
                for (kind, rate, high) in slot.channel.timeline_highs() {
                    match highs.iter_mut().find(|(k, ..)| *k == kind) {
                        // The later wins, whatever the clock rate: compared as times.
                        Some(held)
                            if i128::from(held.2) * i128::from(rate) >= i128::from(high) * i128::from(held.1) => {}
                        Some(held) => *held = (kind, rate, high),
                        None => highs.push((kind, rate, high)),
                    }
                }
            }
        }
        for source in next.iter() {
            if let Source::Slot(slot) = source
                && !previous.iter().any(|old| matches!(old, Source::Slot(s) if Arc::ptr_eq(s, slot)))
            {
                slot.channel.inherit_timeline(&highs);
            }
        }
        let mut stopped = 0;
        for source in previous.iter() {
            if let Source::Slot(slot) = source
                && !next.iter().any(|kept| matches!(kept, Source::Slot(s) if Arc::ptr_eq(s, slot)))
            {
                slot.shutdown();
                stopped += 1;
            }
        }
        stopped
    }

    pub(crate) fn hub(&self) -> Option<Arc<Hub>> {
        self.hub.upgrade()
    }

    /// A reader gave up waiting for this stream's tracks: when the stream is
    /// gated its demand ends at once ([`crate::demand_events`]).
    pub(crate) fn demand_timed_out(&self) {
        if let Some(hub) = self.hub() {
            hub.demand_timed_out(&self.name);
        }
    }

    /// How long a reader waits for this stream's tracks, and how long in all
    /// while a source of it is still starting: the limits' pair, or the
    /// gate's start timeout for both ([`crate::gate`]).
    pub(crate) fn track_timeouts(&self) -> (std::time::Duration, std::time::Duration) {
        let start = self.hub().and_then(|hub| hub.gate_policy(&self.name)).and_then(|policy| policy.start_timeout);
        match start {
            Some(timeout) => (timeout, timeout),
            None => {
                let limits = self.limits.get();
                (limits.probe_timeout, limits.first_track_timeout)
            }
        }
    }

    /// Its aliases, with each one's position.
    pub(crate) fn aliases(&self) -> Vec<(usize, Alias)> {
        aliases_of(&self.sources())
    }

    /// Resolves when the stream is removed.
    pub(crate) fn closed_token(&self) -> CancellationToken {
        self.closed.clone()
    }

    /// Whether the stream was removed (replacing its sources keeps it).
    pub fn is_closed(&self) -> bool {
        self.closed.is_cancelled()
    }

    pub(crate) fn close(&self) {
        self.closed.cancel();
        for source in self.sources().iter() {
            if let Source::Slot(slot) = source {
                slot.shutdown();
            }
        }
        self.derived.close();
    }

    /// Whether anything holds the stream: a consumer (a viewer, a reader, a
    /// preload, a talk line), a source read through an alias or by a stream
    /// made from this one, or a client publishing into it. A stream made from
    /// a `paths:` pattern stays while this is true ([`crate::paths`]).
    pub(crate) fn in_use(&self) -> bool {
        !self.consumers_lock().is_empty()
            || self
                .sources()
                .iter()
                .any(|s| matches!(s, Source::Slot(slot) if slot.demand() > 0 || slot.publisher().is_some()))
    }

    fn consumers_lock(&self) -> MutexGuard<'_, Vec<ConsumerEntry>> {
        self.consumers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn register(self: &Arc<Self>, tag: ConsumerTag) -> Result<Registration, SubscribeError> {
        let mut consumers = self.consumers_lock();
        if consumers.len() >= self.limits.get().max_consumers_per_stream && !eviction::let_one_go(&mut consumers, &tag)
        {
            return Err(SubscribeError::TooManyConsumers);
        }
        let id = self.next_consumer.fetch_add(1, Ordering::Relaxed);
        let stats = Arc::new(ConsumerStats::default());
        let evicted = CancellationToken::new();
        consumers.push(ConsumerEntry { id, tag, stats: stats.clone(), talk: None, evict: evicted.clone() });
        drop(consumers);
        Ok(Registration { stream: self.clone(), id, stats, evicted })
    }

    /// Lists a talk line as a consumer. It is not counted against
    /// `max_consumers_per_stream` (a stream of 64 viewers can still be
    /// talked to): talk has its own bound, `Limits::talk`.
    pub(crate) fn register_talk(self: &Arc<Self>, tag: ConsumerTag, info: Arc<TalkInfo>) -> Registration {
        let id = self.next_consumer.fetch_add(1, Ordering::Relaxed);
        let stats = info.input_stats.clone();
        let evicted = CancellationToken::new();
        self.consumers_lock().push(ConsumerEntry {
            id,
            tag,
            stats: stats.clone(),
            talk: Some(info),
            evict: evicted.clone(),
        });
        Registration { stream: self.clone(), id, stats, evicted }
    }

    /// Subscribes to the media `want` asks for. For each wanted kind, the first
    /// source that offers an accepted codec is taken; a source whose codecs are
    /// unknown is started to find out, and stopped again if it does not fit.
    /// A source that only declares its codecs, with another candidate after
    /// it, is started too, and passed over if its first attempt fails (go2rtc
    /// falls through its sources the same way). The first event of the
    /// subscription is always its track list, within `probe_timeout` of this
    /// call whenever one source delivered.
    pub async fn subscribe(self: &Arc<Self>, want: &Want, tag: ConsumerTag) -> Result<Subscription, SubscribeError> {
        let registration = self.register(tag.clone())?;
        let deadline = Instant::now() + self.track_timeouts().0;
        let picks = self.select(want, tag.feeds_transcode, deadline).await.inspect_err(|error| {
            if matches!(error, SubscribeError::NoMatchingSource) {
                self.demand_timed_out();
            }
        })?;
        Ok(Subscription::new(self.clone(), picks, registration, deadline, tag))
    }

    /// Holds the sources `want` selects open, without reading them.
    pub async fn preload(self: &Arc<Self>, want: &Want) -> Result<Preload, SubscribeError> {
        let registration = self.register(ConsumerTag::new("preload"))?;
        let picks = self.select(want, false, Instant::now() + self.track_timeouts().0).await.inspect_err(|error| {
            if matches!(error, SubscribeError::NoMatchingSource) {
                self.demand_timed_out();
            }
        })?;
        Ok(Preload { _picks: picks, _registration: registration })
    }

    /// The sources `want` reads, unless the stream closes first; for a reader
    /// that feeds a transcode, never a stream's transcode of itself.
    pub(crate) async fn select(
        self: &Arc<Self>,
        want: &Want,
        feeds_transcode: bool,
        deadline: Instant,
    ) -> Result<Vec<Pick>, SubscribeError> {
        if want.is_empty() {
            return Err(SubscribeError::NothingWanted);
        }
        let closed = self.closed.clone();
        tokio::select! {
            biased;
            () = closed.cancelled() => Err(SubscribeError::Closed),
            picks = select::select(self, want, feeds_transcode, deadline) => picks,
        }
    }

    /// The stream as it is now. An alias shows the source it reads in the
    /// stream it names (its state and counters), with the tracks it passes.
    pub fn snapshot(&self) -> StreamSnapshot {
        let mut sources: Vec<SourceSnapshot> = self
            .sources()
            .iter()
            .map(|source| match source {
                Source::Slot(slot) => slot_snapshot(&slot.spec, slot),
                Source::Alias { spec, alias } => self.alias_snapshot(spec, alias),
            })
            .collect();
        let mut consumers: Vec<ConsumerSnapshot> = self
            .consumers_lock()
            .iter()
            .map(|c| ConsumerSnapshot {
                id: c.id,
                kind: c.tag.kind.clone(),
                remote: c.tag.remote.clone(),
                user_agent: c.tag.user_agent.clone(),
                class: c.tag.class,
                frames: c.stats.frames.load(Ordering::Relaxed),
                bytes: c.stats.bytes.load(Ordering::Relaxed),
                dropped: c.stats.dropped.load(Ordering::Relaxed),
                talk: c.talk.as_ref().map(|t| t.snapshot()),
                protocol: c.tag.destination.as_ref().map(|(protocol, _)| protocol.clone()),
                url: c.tag.destination.as_ref().map(|(_, url)| url.clone()),
            })
            .collect();
        // A derived stream's source and readers are this stream's to show;
        // the sound it reads from this very stream is shown once, as this
        // stream's own (its alias row is left out).
        for derived in self.derived.all() {
            let shown = derived.snapshot();
            sources.extend(shown.sources.into_iter().filter(|source| source.reads.is_none()));
            consumers.extend(shown.consumers);
        }
        StreamSnapshot { name: self.name.clone(), sources, consumers }
    }

    fn alias_snapshot(&self, spec: &SourceSpec, alias: &Alias) -> SourceSnapshot {
        let reads = Some(alias.target().to_owned());
        match select::alias_view(self, alias) {
            Ok((slot, kinds)) => {
                let mut snapshot = slot_snapshot(spec, &slot);
                let passed: Vec<bool> = snapshot
                    .tracks
                    .iter()
                    .map(|t| kinds.iter().any(|(kind, wish)| *kind == t.kind && wish.accepts(t.codec)))
                    .collect();
                let mut keep = passed.iter().copied();
                snapshot.tracks.retain(|_| keep.next().unwrap_or(false));
                let mut keep = passed.iter().copied();
                snapshot.track_frames.retain(|_| keep.next().unwrap_or(false));
                SourceSnapshot { reads, ..snapshot }
            }
            Err(why) => SourceSnapshot {
                url: spec.redacted(),
                state: SourceState::Idle,
                tracks: Vec::new(),
                track_frames: Vec::new(),
                frames: 0,
                bytes: 0,
                rejected: 0,
                demand: 0,
                failures: 0,
                last_error: Some(why),
                last_frame_age: None,
                reads,
                talk: None,
                detail: None,
                publisher: None,
                gap: None,
            },
        }
    }
}

/// The aliases among `sources`, with each one's position.
pub(crate) fn aliases_of(sources: &[Source]) -> Vec<(usize, Alias)> {
    sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| match source {
            Source::Alias { alias, .. } => Some((index, alias.clone())),
            Source::Slot(_) => None,
        })
        .collect()
}

fn slot_snapshot(spec: &SourceSpec, slot: &Slot) -> SourceSnapshot {
    SourceSnapshot {
        url: spec.redacted(),
        state: slot.state(),
        tracks: slot.channel.tracks().map(|t| t.to_vec()).unwrap_or_default(),
        track_frames: slot.channel.track_frames(),
        frames: slot.channel.counters.frames.load(Ordering::Relaxed),
        bytes: slot.channel.counters.bytes.load(Ordering::Relaxed),
        rejected: slot.channel.counters.rejected.load(Ordering::Relaxed),
        demand: slot.demand(),
        failures: slot.failures(),
        last_error: slot.last_error(),
        last_frame_age: slot.channel.last_frame().map(|at| at.elapsed()),
        reads: None,
        talk: slot.talker().is_some().then(|| slot.talk.snapshot()),
        detail: slot.detail(),
        publisher: slot.publisher().map(|publisher| publisher.snapshot()),
        gap: slot.gap_snapshot(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_agent_is_kept_bounded_and_on_one_line() {
        let tag = ConsumerTag::new("webrtc/whep").with_user_agent("openIVR-whep/abc123");
        assert_eq!(tag.user_agent.as_deref(), Some("openIVR-whep/abc123"));
        let forged = ConsumerTag::new("rtsp").with_user_agent("a\r\nINF forged line\u{0}");
        assert_eq!(forged.user_agent.as_deref(), Some("a  INF forged line "));
        let long = ConsumerTag::new("rtsp").with_user_agent(&"é".repeat(10_000));
        assert_eq!(long.user_agent.map(|a| a.chars().count()), Some(MAX_USER_AGENT_CHARS));
        assert_eq!(ConsumerTag::new("rtsp").with_user_agent(" \t").user_agent, None);
        assert_eq!(ConsumerTag::new("rtsp").user_agent, None);
    }
}
