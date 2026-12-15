//! What a slot knows of its slate (F24A2, `docs/ARCHITECTURE.md`, "Gap filler"):
//! the stream's [`GapConfig`] and the process-wide count of running generators
//! ([`GapHub`], one per hub), the slot's side of them ([`SlotGap`]: the hooks the
//! ingest and the maintenance routes call, the cause of its last error), and the
//! shape a slate takes. The task that decides when a slate starts and stops is
//! [`control`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use tokio::sync::watch;

use crate::driver::SourceError;
use crate::gap::{GapCause, GapConfig, GapMaker, Shape};
use crate::media::{Codec, MediaKind, TrackInfo};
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
    /// Generators running, over every stream.
    active: AtomicUsize,
    /// Grows at each [`GapHub::set`], so a controller looks again.
    version: watch::Sender<u64>,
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

    pub(crate) fn config(&self, stream: &str) -> Option<Arc<GapConfig>> {
        self.configs.read().unwrap_or_else(PoisonError::into_inner).get(stream).cloned()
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
        }
    }
}

impl SlotGap {
    pub(crate) fn note_error(&self, error: Option<&SourceError>) {
        *self.cause.lock().unwrap_or_else(PoisonError::into_inner) = error.map(cause_of);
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

    /// Whether this slot's stream has a slate configured and a maker to make it.
    pub(crate) fn configured(&self) -> Option<(Arc<dyn GapMaker>, Arc<GapConfig>)> {
        self.link.get()?.setup()
    }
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
