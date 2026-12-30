//! The registry of streams.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard, Weak};

use tokio::time::Instant;

use crate::driver::{Drivers, FactoryCtx, SourceDriver};
use crate::error::{HubError, SpecError};
use crate::limits::{Limits, LimitsCell};
use crate::media::MediaKind;
use crate::slot::Slot;
use crate::spec::SourceSpec;
use crate::stream::{Source, Stream};
use crate::want::MediaWant;

/// Longest stream name, in bytes.
pub const MAX_NAME_LEN: usize = crate::paths::MAX_STREAM_NAME_LEN;

/// All the streams of one server.
pub struct Hub {
    streams: RwLock<BTreeMap<String, Arc<Stream>>>,
    drivers: Drivers,
    limits: LimitsCell,
    /// Where every track's timeline counts from ([`crate::timeline`]): one
    /// time base for every source of the hub.
    epoch: Instant,
    me: Weak<Hub>,
    /// The output memory budget the readers of HTTP and WebSocket egresses
    /// draw from, once the application set it ([`crate::memory`]).
    output_memory: std::sync::OnceLock<Arc<crate::memory::MemoryBudget>>,
    /// What makes the source that encodes a stream's picture in H.264 for a
    /// reader that cannot decode the camera's H.265, once the application
    /// set it ([`crate::h264_transcode`]); never set, there is none.
    h264_transcode: std::sync::OnceLock<crate::h264_transcode::TranscodeSource>,
    /// What makes the slate of a stream whose source is away, once the
    /// application set it ([`crate::gap`]); never set, there is none.
    gap: Arc<crate::slot::GapHub>,
    /// What is asked before a source starts and said after it stopped, once
    /// the application set it ([`crate::gate`]); never set, there is none.
    gate: std::sync::OnceLock<Arc<dyn crate::gate::SourceGate>>,
    /// Who is told of a stream's demand, once the application set it
    /// ([`crate::demand_events`]); never set, nobody is.
    demand_observer: std::sync::OnceLock<Arc<dyn crate::demand_events::DemandObserver>>,
    /// The demand clock of each stream the observer follows.
    demands: std::sync::Mutex<std::collections::HashMap<String, Arc<crate::demand_events::StreamDemand>>>,
    /// The talk lines open and what turns an input into a speaker's format
    /// ([`crate::talk`]).
    pub(crate) talk: crate::talk_seat::TalkHub,
    /// The path table and the streams made from it ([`crate::paths`]).
    pub(crate) paths: crate::paths::PathState,
    /// The outbound pushes ([`crate::push`]).
    pub(crate) pushers: crate::push_registry::Pushers,
    /// Counts the streams made, so that a push waiting for its stream hears
    /// of it.
    appeared: tokio::sync::watch::Sender<u64>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub").field("streams", &self.len()).finish()
    }
}

/// Checks a stream name: the rule of [`crate::paths::StreamName`] (1 to 256
/// bytes of UTF-8, go2rtc's freedom: `a/b`, `a b`, `x:y` and `ü` are names;
/// no control character, `?`, `#` or `\`, no slash at either end, no `.` or
/// `..` segment, nothing under `_publish`).
pub fn validate_name(name: &str) -> Result<(), HubError> {
    crate::paths::validate_stream_name(name).map_err(|_| HubError::BadName)
}

impl Hub {
    /// A hub building sources with `drivers`.
    pub fn new(drivers: Drivers, limits: Limits) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            streams: RwLock::new(BTreeMap::new()),
            drivers,
            limits: LimitsCell::new(limits),
            epoch: Instant::now(),
            me: me.clone(),
            output_memory: std::sync::OnceLock::new(),
            h264_transcode: std::sync::OnceLock::new(),
            gap: Arc::default(),
            gate: std::sync::OnceLock::new(),
            demand_observer: std::sync::OnceLock::new(),
            demands: std::sync::Mutex::default(),
            talk: crate::talk_seat::TalkHub::default(),
            paths: crate::paths::PathState::default(),
            pushers: crate::push_registry::Pushers::default(),
            appeared: tokio::sync::watch::Sender::new(0),
        })
    }

    /// Sets what makes a stream's H.264 transcode, once: a later call is
    /// ignored and returns `false` ([`crate::h264_transcode`]).
    pub fn set_h264_transcode(&self, source: crate::h264_transcode::TranscodeSource) -> bool {
        self.h264_transcode.set(source).is_ok()
    }

    /// Sets the gate of the sources, once: a later call is ignored and returns
    /// `false`. Set it before the streams are made: a source built earlier is
    /// not gated ([`crate::gate`]).
    pub fn set_gate(&self, gate: Arc<dyn crate::gate::SourceGate>) -> bool {
        self.gate.set(gate).is_ok()
    }

    /// Sets who is told when a stream's demand goes from 0 to 1 and when it
    /// ended, once: a later call is ignored and returns `false`. Set it before
    /// the streams are made: a source built earlier is not followed
    /// ([`crate::demand_events`]).
    pub fn set_demand_observer(&self, observer: Arc<dyn crate::demand_events::DemandObserver>) -> bool {
        self.demand_observer.set(observer).is_ok()
    }

    /// The demand clock of `stream`, made on first use, when there is an
    /// observer.
    fn demand_clock(&self, stream: &str) -> Option<Arc<crate::demand_events::StreamDemand>> {
        let observer = self.demand_observer.get()?;
        let mut clocks = self.demands.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Some(
            clocks
                .entry(stream.to_owned())
                .or_insert_with(|| crate::demand_events::StreamDemand::new(stream, observer.clone()))
                .clone(),
        )
    }

    /// The stream is gone: its demand, if announced, ends and its clock is
    /// forgotten.
    pub(crate) fn forget_demand(&self, stream: &str) {
        let clock = self.demands.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(stream);
        if let Some(clock) = clock {
            clock.close();
        }
    }

    /// A reader of `stream` gave up waiting for its tracks: when the stream is
    /// gated its demand ends at once ([`crate::demand_events`]).
    pub(crate) fn demand_timed_out(&self, stream: &str) {
        if self.gate_policy(stream).is_none() {
            return;
        }
        let clock = self.demands.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(stream).cloned();
        if let Some(clock) = clock {
            clock.timed_out();
        }
    }

    /// What the gate changes for `stream`, when it has one and the stream is
    /// gated.
    pub(crate) fn gate_policy(&self, stream: &str) -> Option<crate::gate::GatePolicy> {
        self.gate.get().map(|gate| gate.policy(stream)).filter(|policy| policy.gated)
    }

    /// A slot for source `index` of `stream`, tied to the gate when there is
    /// one.
    fn slot(&self, stream: &str, index: usize, spec: SourceSpec, driver: Arc<dyn SourceDriver>) -> Arc<Slot> {
        let link = self.gate.get().map(|gate| crate::gate::GateLink::new(gate.clone(), stream, index, spec.target()));
        let slot = Slot::new(spec, driver, &self.limits, self.epoch);
        if let Some(link) = link {
            slot.bind_gate(link);
        }
        slot.bind_gap(crate::slot::GapLink::new(self.gap.clone(), stream));
        if let Some(clock) = self.demand_clock(stream) {
            slot.bind_demand_events(clock);
        }
        slot
    }

    /// What makes a stream's H.264 transcode, when one was set.
    pub fn h264_transcode(&self) -> Option<crate::h264_transcode::TranscodeSource> {
        self.h264_transcode.get().copied()
    }

    /// Sets what makes a stream's slate, once: a later call is ignored and
    /// returns `false` ([`crate::gap`]).
    pub fn set_gap_maker(&self, maker: Arc<dyn crate::gap::GapMaker>) -> bool {
        self.gap.set_maker(maker)
    }

    /// What makes a stream's slate, when one was set.
    pub fn gap_maker(&self) -> Option<Arc<dyn crate::gap::GapMaker>> {
        self.gap.maker()
    }

    /// Gives `stream` a slate (`Some`) or takes it away (`None`): while a source
    /// of the stream is away and someone reads it, the application's maker
    /// ([`Self::set_gap_maker`]) makes the slate its readers see
    /// ([`crate::gap`]). The same configuration again changes nothing, and a
    /// reader is never dropped by a change: a slate that lost its configuration
    /// stops, the stream goes on. The stream need not exist yet.
    pub fn set_gap(&self, stream: &str, config: Option<crate::gap::GapConfig>) -> Result<(), crate::gap::GapError> {
        self.gap.set(stream, config)
    }

    /// Gives every stream no [`Self::set_gap`] named the configuration
    /// `resolver` returns for its name (the application's `*` and pattern
    /// selectors), or none (`None` takes it away). It is asked when a slot
    /// looks, so a stream made after the start (through the API, a reload) is
    /// covered too; an explicit [`Self::set_gap`] wins, and the answer is
    /// bound-checked like one.
    pub fn set_gap_resolver(&self, resolver: Option<crate::gap::GapResolver>) {
        self.gap.set_resolver(resolver);
    }

    /// The slate configuration of `stream`, when it has one (set, or resolved).
    pub fn gap_config(&self, stream: &str) -> Option<Arc<crate::gap::GapConfig>> {
        self.gap.config(stream)
    }

    /// Slates running now, over every stream.
    pub fn gaps_running(&self) -> usize {
        self.gap.running()
    }

    /// The operator's maintenance slate: while `stream` is read, its readers
    /// see a slate with the cause `forced` whatever its source does (`Some`),
    /// until it is lifted (`None`) or its `lasts` is up; the stream's own
    /// configuration, or the default, makes it, and the cutover is the one of
    /// any slate, in both directions, with no reader dropped. The stream must
    /// exist and a maker be installed ([`Self::set_gap_maker`]).
    pub fn force_gap(&self, stream: &str, force: Option<crate::gap::GapForce>) -> Result<(), crate::gap::GapError> {
        if force.is_some() && self.get(stream).is_none() {
            return Err(crate::gap::GapError::Invalid("unknown stream"));
        }
        self.gap.force(stream, force)
    }

    /// The maintenance slate set on `stream`, when there is one.
    pub fn forced_gap(&self, stream: &str) -> Option<crate::gap::ForcedGap> {
        self.gap.forced(stream)
    }

    /// Sets the output memory budget, once: a later call is ignored and
    /// returns `false`.
    pub fn set_output_memory(&self, budget: Arc<crate::memory::MemoryBudget>) -> bool {
        self.output_memory.set(budget).is_ok()
    }

    /// The output memory budget, when one is set.
    pub fn output_memory(&self) -> Option<&Arc<crate::memory::MemoryBudget>> {
        self.output_memory.get()
    }

    /// The instant every track's timeline counts from: a frame received then
    /// would be at 0 ([`crate::timeline`]).
    pub fn epoch(&self) -> Instant {
        self.epoch
    }

    /// The hub itself, as its streams and drivers hold it.
    pub(crate) fn me(&self) -> Weak<Hub> {
        self.me.clone()
    }

    /// Changes each time a stream is made: what a task that must do
    /// something for every new stream (the slate's `hold`) waits on.
    pub fn appeared(&self) -> tokio::sync::watch::Receiver<u64> {
        self.appeared.subscribe()
    }

    /// The factories its sources are built with.
    pub(crate) fn drivers(&self) -> &Drivers {
        &self.drivers
    }

    /// Every scheme a source of this hub may have, sorted.
    pub fn schemes(&self) -> Vec<String> {
        self.drivers.schemes()
    }

    /// The limits every stream of this hub enforces now: a snapshot, which a
    /// later [`Hub::set_limits`] does not change.
    pub fn limits(&self) -> Arc<Limits> {
        self.limits.get()
    }

    /// The cell the streams and slots read their limits from.
    pub(crate) fn limits_cell(&self) -> &LimitsCell {
        &self.limits
    }

    /// Applies the live part of `wanted` ([`crate::limits::LIVE_LIMITS`]) while
    /// the hub runs and returns the names of the fields that changed; the rest
    /// of `wanted` is ignored (those need a restart). Nothing running is cut:
    /// a lowered `max_streams` or `max_consumers_per_stream` refuses the next
    /// newcomer and leaves what is there; a changed grace or queue budget is
    /// read by the next idle check or the next subscription; the keyframe
    /// cache is resized in place (a cached group that no longer fits is
    /// dropped, so that no consumer starts from one the setting forbids).
    pub fn set_limits(&self, wanted: &Limits) -> Vec<&'static str> {
        let now = self.limits.get();
        let changed = now.live_changes(wanted);
        if changed.is_empty() {
            return changed;
        }
        self.limits.set(now.with_live_from(wanted));
        if changed.contains(&"gop_cache_bytes") {
            for stream in self.streams() {
                stream.set_gop_cache_bytes(wanted.gop_cache_bytes);
            }
        }
        changed
    }

    /// Takes `name` out of the registry without closing it.
    pub(crate) fn take_out(&self, name: &str) {
        self.write().remove(name);
    }

    /// Forgets what the hub keeps beside a stream that is gone.
    pub(crate) fn forget_beside(&self, name: &str) {
        self.gap.forget(name);
        self.forget_demand(name);
    }

    pub(crate) fn weak(&self) -> Weak<Hub> {
        self.me.clone()
    }

    fn read(&self) -> RwLockReadGuard<'_, BTreeMap<String, Arc<Stream>>> {
        self.streams.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, BTreeMap<String, Arc<Stream>>> {
        self.streams.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Creates or replaces a stream. Replacing a stream with the very same
    /// sources changes nothing (its consumers keep watching); replacing it
    /// with different ones changes its list of sources in place: the stream,
    /// its consumers (WebRTC, RTSP, HTTP, those reading it through an alias)
    /// and its derived streams stay, a source that is in both lists is kept
    /// running as it is, and a consumer that read a source that is gone goes
    /// on with the new ones from their next keyframe, on the same timeline
    /// (go2rtc keeps its consumers too; MediaMTX reloads without ending its
    /// readers). A stream whose aliases would lead back to it is refused
    /// ([`SpecError::Cycle`]).
    pub fn upsert<S: AsRef<str>>(&self, name: &str, sources: &[S]) -> Result<Arc<Stream>, HubError> {
        let stream = self.put(name, sources, false)?;
        // Written by the file or the API: it is the operator's now, not the
        // path table's to remove.
        self.paths.forget(name);
        Ok(stream)
    }

    /// [`Self::upsert`], or with `only_new` the stream already there left as
    /// it is.
    pub(crate) fn put<S: AsRef<str>>(
        &self,
        name: &str,
        sources: &[S],
        only_new: bool,
    ) -> Result<Arc<Stream>, HubError> {
        validate_name(name)?;
        if sources.is_empty() {
            return Err(HubError::NoSources);
        }
        if sources.len() > self.limits.get().max_sources_per_stream {
            return Err(HubError::TooManySources);
        }
        let specs = sources
            .iter()
            .enumerate()
            .map(|(index, raw)| SourceSpec::parse(raw.as_ref()).map_err(|error| HubError::Spec { index, error }))
            .collect::<Result<Vec<_>, _>>()?;
        // The `publisher:` that a client's arrival added to the stream
        // ([`crate::Ingest`]) is not part of its entry: the same entry again
        // changes nothing, and a different one keeps the client.
        if let Some(existing) = self.get(name)
            && existing.persistent_specs().iter().eq(specs.iter())
        {
            return Ok(existing);
        }
        let ctx = FactoryCtx::new(self.me.clone(), name);
        let built = specs
            .into_iter()
            .enumerate()
            .map(|(index, spec)| {
                let driver = self.drivers.build(&spec, &ctx).map_err(|error| HubError::Spec { index, error })?;
                Ok((spec, driver))
            })
            .collect::<Result<Vec<_>, HubError>>()?;
        let mut streams = self.write();
        let existing = streams.get(name).cloned();
        if only_new && let Some(existing) = existing {
            return Ok(existing);
        }
        if existing.is_none() && streams.len() >= self.limits.get().max_streams {
            return Err(HubError::TooManyStreams);
        }
        // A source the stream already runs is kept as it is (one connection
        // to a camera, its cached group of pictures and its readers), each
        // standing for one source of the new list at most.
        let mut reusable = existing.as_ref().map(|stream| stream.sources().to_vec()).unwrap_or_default();
        let mut sources: Vec<Source> = built
            .into_iter()
            .enumerate()
            .map(|(index, (spec, driver))| match driver.alias() {
                Some(alias) => Source::Alias { spec, alias: alias.clone() },
                None => {
                    let at = reusable.iter().position(|old| matches!(old, Source::Slot(slot) if slot.spec == spec));
                    match at.map(|at| reusable.remove(at)) {
                        Some(kept @ Source::Slot(_)) => kept,
                        _ => Source::Slot(self.slot(name, index, spec, driver)),
                    }
                }
            })
            .collect();
        if let Some(existing) = &existing {
            for held in existing.sources().iter() {
                let carried = matches!(held, Source::Slot(slot) if slot.transient())
                    && !sources
                        .iter()
                        .any(|next| matches!((next, held), (Source::Slot(a), Source::Slot(b)) if Arc::ptr_eq(a, b)));
                if carried && sources.len() < self.limits.get().max_sources_per_stream {
                    sources.push(held.clone());
                }
            }
        }
        // Under the write lock: two upserts that each close half of a
        // cycle cannot both pass.
        if let Some((index, path)) = cycle(&streams, name, &sources) {
            return Err(HubError::Spec { index, error: SpecError::Cycle(path) });
        }
        let Some(existing) = existing else {
            let stream = Stream::new(name.to_owned(), sources, self.limits.clone(), self.me.clone());
            streams.insert(name.to_owned(), stream.clone());
            drop(streams);
            self.appeared.send_modify(|made| *made = made.wrapping_add(1));
            return Ok(stream);
        };
        // Still under the write lock: another upsert of this name reads the
        // list this one leaves, never one with a source already stopped.
        let stopped = existing.replace_sources(sources);
        drop(streams);
        tracing::info!(stream = name, stopped, "stream's sources replaced in place; its consumers go on");
        Ok(existing)
    }

    /// Whether [`Self::upsert`] would take `sources` for `name` as far as it
    /// can be known without changing anything: the name, the number of
    /// sources, each one's parse and driver, and a loop through aliases. The
    /// one refusal left to the call itself is the stream limit (and a race
    /// with another call). Nothing is started, held or replaced - the
    /// configuration API's dry run and validation read it (F21G3).
    pub fn check<S: AsRef<str>>(&self, name: &str, sources: &[S]) -> Result<(), HubError> {
        validate_name(name)?;
        if sources.is_empty() {
            return Err(HubError::NoSources);
        }
        if sources.len() > self.limits.get().max_sources_per_stream {
            return Err(HubError::TooManySources);
        }
        let ctx = FactoryCtx::new(self.me.clone(), name);
        let mut aliases = Vec::new();
        let mut origin = Vec::new();
        for (index, raw) in sources.iter().enumerate() {
            let spec = SourceSpec::parse(raw.as_ref()).map_err(|error| HubError::Spec { index, error })?;
            let driver = self.drivers.build(&spec, &ctx).map_err(|error| HubError::Spec { index, error })?;
            if let Some(alias) = driver.alias() {
                aliases.push(Source::Alias { spec, alias: alias.clone() });
                origin.push(index);
            }
        }
        if let Some((at, path)) = cycle(&self.read(), name, &aliases) {
            let index = origin.get(at).copied().unwrap_or(at);
            return Err(HubError::Spec { index, error: SpecError::Cycle(path) });
        }
        Ok(())
    }

    /// Stops every source `name`'s stream runs now and lets the hub start
    /// each again at its next demand (the API's
    /// `POST /api/v1/streams/{name}/restart`, F21C1): a camera that rebooted
    /// is reached again without waiting for its own stall timeout. The same
    /// mechanism as a `publisher:` client leaving (`crate::ingest`): a fresh
    /// [`crate::slot::Slot`] with the same driver and spec takes the old
    /// one's place ([`Stream::replace_sources`]), so readers keep watching
    /// and resolve against the new source's next keyframe. An alias
    /// (`stream:` reading a sibling) is left as it is: restarting it has no
    /// meaning of its own, only the stream it names does. `None` when there
    /// is no such stream; otherwise the number of sources restarted (0 for a
    /// stream whose only sources are aliases).
    pub fn restart(&self, name: &str) -> Option<usize> {
        let stream = self.get(name)?;
        let current = stream.sources();
        let mut restarted = 0usize;
        let next: Vec<Source> = current
            .iter()
            .enumerate()
            .map(|(index, source)| match source {
                Source::Slot(slot) => {
                    restarted += 1;
                    Source::Slot(self.slot(name, index, slot.spec.clone(), slot.driver()))
                }
                other @ Source::Alias { .. } => other.clone(),
            })
            .collect();
        stream.replace_sources(next);
        Some(restarted)
    }

    /// Removes a stream; its consumers end. Whether it existed.
    pub fn remove(&self, name: &str) -> bool {
        let removed = self.write().remove(name);
        self.paths.forget(name);
        match removed {
            Some(stream) => {
                stream.close();
                self.gap.forget(name);
                self.forget_demand(name);
                true
            }
            None => false,
        }
    }

    /// Removes `stream` if it is still the one under its name, as
    /// [`Self::remove`] does: a stream made again under the same name since is
    /// left alone. Whether it was removed.
    pub(crate) fn remove_stream(&self, stream: &Arc<Stream>) -> bool {
        let mut streams = self.write();
        if !streams.get(stream.name()).is_some_and(|held| Arc::ptr_eq(held, stream)) {
            return false;
        }
        streams.remove(stream.name());
        drop(streams);
        self.paths.forget(stream.name());
        stream.close();
        self.forget_demand(stream.name());
        true
    }

    /// A stream by name.
    pub fn get(&self, name: &str) -> Option<Arc<Stream>> {
        self.read().get(name).cloned()
    }

    /// Every stream, by name.
    pub fn streams(&self) -> Vec<Arc<Stream>> {
        self.read().values().cloned().collect()
    }

    /// Number of streams.
    pub fn len(&self) -> usize {
        self.read().len()
    }

    /// Whether there is no stream.
    pub fn is_empty(&self) -> bool {
        self.read().is_empty()
    }

    /// Stops every push and closes every stream.
    pub fn shutdown(&self) {
        self.pushers.clear();
        self.paths.clear();
        let streams = std::mem::take(&mut *self.write());
        for stream in streams.values() {
            stream.close();
        }
    }
}

/// The first alias of `stream` through which one media would come back to
/// it, with the path from that alias back (`b -> c -> a`). Media are followed
/// apart, each wish narrowed by the queries on the way as resolution narrows
/// it ([`crate::select`]): `a`'s sound read from `b` and `b`'s picture read
/// from `a` is no cycle, no media ever returning where it left. A wish no
/// narrower than any consumer's (every codec) is followed, so any loop
/// resolution could enter is found. Each stream is entered once per wish per
/// alias of `stream`, so the walk is bounded by the hub's streams.
fn cycle(streams: &BTreeMap<String, Arc<Stream>>, name: &str, sources: &[Source]) -> Option<(usize, String)> {
    for (index, first) in crate::stream::aliases_of(sources) {
        for kind in MediaKind::WITH_DATA {
            let wish = MediaWant::Any.narrow(first.want().get(kind));
            if !wish.is_wanted() {
                continue;
            }
            let mut seen = HashSet::from([(first.target().to_owned(), wish.clone())]);
            let mut paths: Vec<(Vec<String>, MediaWant)> = vec![(vec![first.target().to_owned()], wish)];
            while let Some((path, wish)) = paths.pop() {
                let Some(last) = path.last() else { continue };
                if last == name {
                    return Some((index, path.join(" -> ")));
                }
                let Some(next) = streams.get(last.as_str()) else { continue };
                let next_aliases = next.aliases();
                for (_, alias) in &next_aliases {
                    let narrowed = wish.narrow(alias.want().get(kind));
                    if narrowed.is_wanted() && seen.insert((alias.target().to_owned(), narrowed.clone())) {
                        let mut longer = path.clone();
                        longer.push(alias.target().to_owned());
                        paths.push((longer, narrowed));
                    }
                }
            }
        }
    }
    None
}
