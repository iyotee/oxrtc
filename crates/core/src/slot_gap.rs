//! What a slot knows of its slate (F24A2, `docs/ARCHITECTURE.md`, "Gap filler"):
//! the stream's [`GapConfig`] and the process-wide count of running generators
//! ([`GapHub`], one per hub), the slot's side of them ([`SlotGap`]: the hooks the
//! ingest and the maintenance routes call, the cause of its last error), and the
//! shape a slate takes. The task that decides when a slate starts and stops is
//! [`control`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::SystemTime;

use tokio::sync::watch;

use crate::driver::SourceError;
use crate::gap::{GapCause, GapConfig, GapError, GapMaker, GapResolver, Shape};
use crate::gap_force::{ForcedGap, ForcedSet, GapForce};
use crate::media::{Codec, CodecParams, MediaKind, TrackInfo};
use crate::slot::Slot;

#[path = "slot_gap_control.rs"]
pub(super) mod control;

/// Streams with a slate configured, at most: a name beyond it is refused.
pub const MAX_CONFIGURED: usize = 4096;

/// The slates of one hub: what makes them, which streams have one, how many run.
#[derive(Default)]
pub(crate) struct GapHub {
    maker: OnceLock<Arc<dyn GapMaker>>,
    configs: RwLock<HashMap<String, Arc<GapConfig>>>,
    /// Asked for a name `configs` does not hold.
    resolver: RwLock<Option<GapResolver>>,
    /// Generators running, over every stream.
    active: AtomicUsize,
    /// Grows at each [`GapHub::set`], so a controller looks again.
    version: watch::Sender<u64>,
    /// The maintenance slates ([`GapHub::force`]).
    forced: ForcedSet,
}

impl GapHub {
    pub(crate) fn set_maker(&self, maker: Arc<dyn GapMaker>) -> bool {
        let set = self.maker.set(maker).is_ok();
        if set {
            self.version.send_modify(|v| *v = v.wrapping_add(1));
        }
        set
    }

    pub(crate) fn maker(&self) -> Option<Arc<dyn GapMaker>> {
        self.maker.get().cloned()
    }

    /// Gives `stream` a slate configuration, or takes it away (`None`): the
    /// same one again changes nothing.
    pub(crate) fn set(&self, stream: &str, config: Option<GapConfig>) -> Result<(), crate::gap::GapError> {
        let mut configs = self.configs.write().unwrap_or_else(PoisonError::into_inner);
        match config {
            Some(config) => {
                config.check()?;
                if configs.get(stream).is_some_and(|old| **old == config) {
                    return Ok(());
                }
                if configs.len() >= MAX_CONFIGURED && !configs.contains_key(stream) {
                    return Err(crate::gap::GapError::Invalid("too many streams with a slate"));
                }
                configs.insert(stream.to_owned(), Arc::new(config));
            }
            None => {
                if configs.remove(stream).is_none() {
                    return Ok(());
                }
            }
        }
        drop(configs);
        self.version.send_modify(|v| *v = v.wrapping_add(1));
        Ok(())
    }

    /// What gives a stream without a configuration of its own one, or nothing
    /// (`None`); a controller looks again, as after [`GapHub::set`].
    pub(crate) fn set_resolver(&self, resolver: Option<GapResolver>) {
        *self.resolver.write().unwrap_or_else(PoisonError::into_inner) = resolver;
        self.version.send_modify(|v| *v = v.wrapping_add(1));
    }

    /// The configuration set for `stream`, else what the resolver says of it. A
    /// resolved one that breaks a bound ([`GapConfig::check`]) is no one.
    ///
    /// A stream with a maintenance slate ([`GapHub::force`]) always has one:
    /// its own, or the default, with the operator's text for the `forced`
    /// cause.
    pub(crate) fn config(&self, stream: &str) -> Option<Arc<GapConfig>> {
        let base = self.base_config(stream);
        let Some(forced) = self.forced.get(stream) else { return base };
        let mut config = base.map(|base| (*base).clone()).unwrap_or_default();
        // The maintenance slate says the operator's words: not the stream's own
        // file or picture, which may not be playable and would leave the camera
        // shown.
        config.file = None;
        config.image = None;
        if forced.text.is_some() {
            config.text.forced = forced.text;
        }
        Some(Arc::new(config))
    }

    fn base_config(&self, stream: &str) -> Option<Arc<GapConfig>> {
        if let Some(own) = self.configs.read().unwrap_or_else(PoisonError::into_inner).get(stream) {
            return Some(own.clone());
        }
        let resolver = self.resolver.read().unwrap_or_else(PoisonError::into_inner).clone()?;
        resolver(stream).filter(|config| config.check().is_ok())
    }

    /// Shows `stream`'s readers a maintenance slate whatever its source does
    /// (`Some`), or lifts it (`None`); the same request again changes nothing
    /// a reader sees, and a reader is never dropped by either. It needs a
    /// maker ([`GapHub::set_maker`]) and a running runtime when it has an end.
    pub(crate) fn force(self: &Arc<Self>, stream: &str, force: Option<GapForce>) -> Result<(), GapError> {
        if force.is_some() && self.maker().is_none() {
            return Err(GapError::Invalid("no slate maker is installed"));
        }
        let hub = self.clone();
        let name = stream.to_owned();
        let changed = self.forced.set(stream, force, MAX_CONFIGURED, |generation, lasts| {
            let runtime = tokio::runtime::Handle::try_current()
                .map_err(|_| GapError::Invalid("a maintenance slate with an end needs a running server"))?;
            Ok(runtime
                .spawn(async move {
                    tokio::time::sleep(lasts).await;
                    if hub.forced.expire(&name, generation) {
                        tracing::info!(stream = %name, "maintenance slate ended");
                        hub.bump();
                    }
                })
                .abort_handle())
        })?;
        if changed {
            self.bump();
        }
        Ok(())
    }

    /// The maintenance slate set on `stream`, if any.
    pub(crate) fn forced(&self, stream: &str) -> Option<ForcedGap> {
        self.forced.get(stream)
    }

    /// A stream is gone: its maintenance slate with it.
    pub(crate) fn forget(&self, stream: &str) {
        if self.forced.forget(stream) {
            self.bump();
        }
    }

    fn bump(&self) {
        self.version.send_modify(|v| *v = v.wrapping_add(1));
    }

    /// Generators running now.
    pub(crate) fn running(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    fn subscribe(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }

    /// Counts one more generator, unless `max` run already.
    fn count(self: &Arc<Self>, max: usize) -> Option<Counted> {
        self.active.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < max).then_some(n + 1)).ok()?;
        Some(Counted(self.clone()))
    }
}

/// One running generator in the hub's count; dropping it gives the place back.
pub(super) struct Counted(Arc<GapHub>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A slot's tie to its hub's slates and its stream's name.
#[derive(Clone)]
pub(crate) struct GapLink {
    hub: Arc<GapHub>,
    stream: String,
}

impl GapLink {
    pub(crate) fn new(hub: Arc<GapHub>, stream: &str) -> Self {
        Self { hub, stream: stream.to_owned() }
    }

    /// The stream this source belongs to.
    pub(super) fn stream_name(&self) -> &str {
        &self.stream
    }

    /// The maintenance slate set on this stream.
    pub(super) fn forced(&self) -> Option<ForcedGap> {
        self.hub.forced(&self.stream)
    }

    /// What makes this stream's slate and how, when it has both.
    pub(super) fn setup(&self) -> Option<(Arc<dyn GapMaker>, Arc<GapConfig>)> {
        Some((self.hub.maker()?, self.hub.config(&self.stream)?))
    }
}

/// What a slot keeps for its slate.
pub(crate) struct SlotGap {
    pub(super) link: OnceLock<GapLink>,
    /// The cause its last failed attempt gives a slate, until a run delivers.
    cause: Mutex<Option<GapCause>>,
    /// Whether a client holds a passive source ([`Slot::set_present`]).
    pub(super) present: watch::Sender<bool>,
    /// The operator's maintenance slate ([`Slot::set_forced`]).
    pub(super) forced: watch::Sender<bool>,
    /// When the last run that delivered last delivered, kept past the
    /// channel's reset at the next attempt.
    delivery: Mutex<Option<tokio::time::Instant>>,
    /// What was said in the log for the current outage, once.
    pub(super) said: AtomicBool,
    /// The last change of shape told in the log, so that the same change at
    /// every outage is told once.
    changed: Mutex<Option<String>>,
    /// The slate running now: its cause and when the source went away.
    running: Mutex<Option<(GapCause, SystemTime)>>,
}

impl Default for SlotGap {
    fn default() -> Self {
        Self {
            link: OnceLock::new(),
            cause: Mutex::new(None),
            present: watch::Sender::new(false),
            forced: watch::Sender::new(false),
            delivery: Mutex::new(None),
            said: AtomicBool::new(false),
            changed: Mutex::new(None),
            running: Mutex::new(None),
        }
    }
}

impl SlotGap {
    pub(crate) fn note_error(&self, error: Option<&SourceError>) {
        *self.cause.lock().unwrap_or_else(PoisonError::into_inner) = error.map(cause_of);
    }

    /// The controller says which slate runs (`None`: none).
    pub(super) fn set_running(&self, running: Option<(GapCause, SystemTime)>) {
        *self.running.lock().unwrap_or_else(PoisonError::into_inner) = running;
    }

    pub(crate) fn running(&self) -> Option<(GapCause, SystemTime)> {
        *self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the operator's maintenance slate is set on this source: the
    /// slot's own flag ([`Slot::set_forced`]) or its stream's
    /// ([`GapHub::force`]).
    pub(super) fn forced_now(&self) -> bool {
        *self.forced.borrow() || self.link.get().is_some_and(|link| link.hub.forced(&link.stream).is_some())
    }

    pub(crate) fn note_delivery(&self, at: tokio::time::Instant) {
        *self.delivery.lock().unwrap_or_else(PoisonError::into_inner) = Some(at);
    }

    pub(super) fn last_delivery(&self) -> Option<tokio::time::Instant> {
        *self.delivery.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn last_cause(&self) -> Option<GapCause> {
        *self.cause.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the log says when the source takes over from a slate of another
    /// shape (`h264 -> h265`), or `None` when the shape is the same or the
    /// same change was told already: a camera that is H.265 behind an H.264
    /// slate says it at the first outage, not at every one.
    pub(super) fn shape_change(&self, slate: &[TrackInfo], live: &[TrackInfo]) -> Option<String> {
        let key = |tracks: &[TrackInfo]| -> Vec<_> {
            tracks.iter().map(|t| (t.kind, t.codec, t.clock_rate, t.channels)).collect()
        };
        if key(slate) == key(live) {
            return None;
        }
        let text = format!("{} -> {}", describe(slate), describe(live));
        let mut told = self.changed.lock().unwrap_or_else(PoisonError::into_inner);
        if told.as_deref() == Some(text.as_str()) {
            return None;
        }
        *told = Some(text.clone());
        Some(text)
    }

    /// Whether this slot's stream has a slate configured and a maker to make it.
    pub(crate) fn configured(&self) -> Option<(Arc<dyn GapMaker>, Arc<GapConfig>)> {
        self.link.get()?.setup()
    }
}

/// A track list in the words of a log line: the codecs, with the picture's size
/// where the parameters carry it.
fn describe(tracks: &[TrackInfo]) -> String {
    if tracks.is_empty() {
        return "no track".to_owned();
    }
    let words: Vec<String> = tracks
        .iter()
        .map(|track| match &track.params {
            CodecParams::Vp8 { width, height } | CodecParams::Vp9 { width, height, .. } => {
                format!("{} {width}x{height}", track.codec.as_str())
            }
            _ => track.codec.as_str().to_owned(),
        })
        .collect();
    words.join(" + ")
}

/// The cause a failed attempt gives a slate: credentials refused, a source the
/// input turns down or this build cannot read, else the source is away.
pub(crate) fn cause_of(error: &SourceError) -> GapCause {
    match error {
        SourceError::Auth => GapCause::Refused,
        SourceError::Unsupported(_) | SourceError::Declined(_) => GapCause::Failed,
        _ => GapCause::Away,
    }
}

/// The shape a slate takes (3.4 item 2): the stream's configured tracks, else
/// what the source declares, else the last list it announced in this process,
/// else H.264 alone; a codec the maker cannot make becomes `codec` (or H.264),
/// and a kind it cannot make at all has no track. Empty when nothing can be
/// made.
pub(crate) fn shape(slot: &Slot, config: &GapConfig, maker: &dyn GapMaker) -> Shape {
    let last = slot.channel.last_shape();
    let wanted: Shape = if let Some(tracks) = &config.tracks {
        tracks.clone()
    } else if let Some(declared) = slot.declared().filter(|declared| !declared.is_empty()) {
        declared.into_iter().map(|(kind, codec)| declared_track(kind, codec, last.as_deref())).collect()
    } else if let Some(last) = last.filter(|last| !last.is_empty()) {
        last
    } else {
        vec![TrackInfo::video(Codec::H264)]
    };
    wanted.into_iter().filter_map(|track| makeable(track, config, maker)).collect()
}

/// A track of what a source declares: the one its last list had for that codec
/// (its parameter sets and rate), else the usual one.
fn declared_track(kind: MediaKind, codec: Codec, last: Option<&[TrackInfo]>) -> TrackInfo {
    if let Some(known) = last.and_then(|last| last.iter().find(|t| t.codec == codec)) {
        return known.clone();
    }
    match kind {
        MediaKind::Video => TrackInfo::video(codec),
        MediaKind::Data => TrackInfo::data(codec),
        MediaKind::Audio => match codec {
            Codec::Pcma | Codec::Pcmu | Codec::G726 => TrackInfo::audio(codec, 8_000, 1),
            Codec::G722 => TrackInfo::audio(codec, 8_000, 1),
            _ => TrackInfo::audio(codec, 48_000, 2),
        },
    }
}

fn makeable(track: TrackInfo, config: &GapConfig, maker: &dyn GapMaker) -> Option<TrackInfo> {
    if maker.supports(track.codec) {
        return Some(track);
    }
    if track.kind != MediaKind::Video {
        return None;
    }
    [config.codec, Some(Codec::H264)]
        .into_iter()
        .flatten()
        .find(|codec| codec.kind() == MediaKind::Video && maker.supports(*codec))
        .map(TrackInfo::video)
}

/// The shape a consumer that asks before the source has spoken may rely on:
/// only one the slate is sure of (configured, or the source's last list).
pub(crate) fn known_shape(slot: &Slot, config: &GapConfig, maker: &dyn GapMaker) -> Option<Shape> {
    if config.tracks.is_none() && slot.channel.last_shape().is_none() {
        return None;
    }
    let shape = shape(slot, config, maker);
    (!shape.is_empty()).then_some(shape)
}

#[cfg(test)]
#[path = "slot_gap_tests.rs"]
mod tests;
