//! What a speaker's source remembers and what a line holds: who has the
//! speaker, the cached probe, the place a line takes in the hub and in the
//! stream's listing, and what its consumer entry shows.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use tokio::time::{Instant, timeout};
use tokio_util::sync::CancellationToken;

use crate::hub::Hub;
use crate::info::{TalkSnapshot, TalkSourceSnapshot, TalkState};
use crate::slot::Slot;
use crate::stream::{ConsumerStats, Registration};
use crate::talk::{ConverterStats, TalkAdapter, TalkError, TalkFormat, TalkLimits, TalkTakeover, Talker};

/// What the hub keeps for talk: the lines open and the adapter.
#[derive(Default)]
pub(crate) struct TalkHub {
    pub(crate) active: std::sync::atomic::AtomicUsize,
    pub(crate) adapter: OnceLock<Arc<dyn TalkAdapter>>,
}

/// Why and when a line ended, shared by its handle, its task and its open.
pub(crate) struct Ending {
    reason: Mutex<Option<TalkError>>,
    pub(crate) token: CancellationToken,
}

impl Ending {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self { reason: Mutex::new(None), token: CancellationToken::new() })
    }

    /// Ends the line with `error` (the first reason is kept).
    pub(crate) fn end(&self, error: TalkError) {
        {
            let mut reason = self.reason.lock().unwrap_or_else(PoisonError::into_inner);
            if reason.is_none() {
                *reason = Some(error);
            }
        }
        self.token.cancel();
    }

    pub(crate) fn reason(&self) -> Option<TalkError> {
        self.reason.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(crate) fn is_ended(&self) -> bool {
        self.token.is_cancelled()
    }
}

/// What a source remembers of its speaker: who holds it and what it took
/// when it was last probed.
#[derive(Default)]
pub(crate) struct TalkSeat {
    occupant: Mutex<Option<Occupant>>,
    next_id: AtomicU64,
    probe: tokio::sync::Mutex<Option<Probed>>,
    view: Mutex<TalkSourceSnapshot>,
}

struct Occupant {
    id: u64,
    ending: Arc<Ending>,
}

struct Probed {
    at: Instant,
    result: Result<Vec<TalkFormat>, TalkError>,
}

impl TalkSeat {
    fn occupant(&self) -> MutexGuard<'_, Option<Occupant>> {
        self.occupant.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What a listing shows of the source's speaker.
    pub(crate) fn snapshot(&self) -> TalkSourceSnapshot {
        let mut view = self.view.lock().unwrap_or_else(PoisonError::into_inner).clone();
        view.line = self.occupant().as_ref().is_some_and(|o| !o.ending.is_ended());
        view
    }

    /// The speaker's formats: cached ([`TalkLimits::probe_cache`], a missing
    /// speaker for [`TalkLimits::negative_cache`]), one probe at a time per
    /// source, bounded by the open timeout.
    pub(crate) async fn formats(
        &self,
        talker: &Arc<dyn Talker>,
        limits: &TalkLimits,
        cancel: &CancellationToken,
    ) -> Result<Vec<TalkFormat>, TalkError> {
        let mut cache = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(TalkError::Stopped),
            cache = self.probe.lock() => cache,
        };
        if let Some(known) = cache.as_ref() {
            let keep = match &known.result {
                Err(TalkError::NoSpeaker(_)) => limits.negative_cache,
                _ => limits.probe_cache,
            };
            if known.at.elapsed() < keep {
                return known.result.clone();
            }
        }
        let asked = talker.formats(cancel.clone());
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(TalkError::Stopped),
            answer = timeout(limits.open_timeout, asked) => answer.unwrap_or(Err(TalkError::TimedOut(limits.open_timeout))),
        };
        let result = match result {
            Ok(formats) if formats.is_empty() => Err(TalkError::NoSpeaker("the speaker lists no format".to_owned())),
            other => other,
        };
        // Only what the speaker said is remembered: a camera that did not
        // answer, refused us or was busy is asked again.
        let keeps = matches!(&result, Ok(_) | Err(TalkError::NoSpeaker(_)));
        let mut view = self.view.lock().unwrap_or_else(PoisonError::into_inner);
        view.probed = keeps;
        match &result {
            Ok(formats) => {
                view.formats = formats.iter().map(TalkFormat::name).collect();
                view.reason = None;
            }
            Err(error) => {
                view.formats.clear();
                view.reason = Some(error.to_string());
            }
        }
        drop(view);
        *cache = keeps.then(|| Probed { at: Instant::now(), result: result.clone() });
        result
    }
}

/// A place at a speaker: held for as long as a line is open or opening.
pub(crate) struct Claim {
    slot: Arc<Slot>,
    hub: Arc<Hub>,
    id: u64,
}

impl Claim {
    pub(crate) fn take(
        hub: &Arc<Hub>,
        slot: &Arc<Slot>,
        ending: &Arc<Ending>,
        takeover: TalkTakeover,
        max_total: usize,
    ) -> Result<Self, TalkError> {
        let seat = &slot.talk;
        let mut occupant = seat.occupant();
        if let Some(old) = occupant.as_ref().filter(|o| !o.ending.is_ended()) {
            match takeover {
                TalkTakeover::Refuse => {
                    return Err(TalkError::Busy("a line is already open to this speaker (takeover=refuse)".to_owned()));
                }
                // The newest wins; the older line ends.
                TalkTakeover::Replace => old.ending.end(TalkError::TakenOver),
            }
        }
        // An older line, live or already ended but not yet released, holds a
        // count: the new one takes its place and its count over.
        if occupant.is_none() {
            let took =
                hub.talk.active.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| (n < max_total).then_some(n + 1));
            if took.is_err() {
                return Err(TalkError::Limit(format!("{max_total} talk lines are open")));
            }
        }
        let id = seat.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        *occupant = Some(Occupant { id, ending: ending.clone() });
        Ok(Self { slot: slot.clone(), hub: hub.clone(), id })
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut occupant = self.slot.talk.occupant();
        if occupant.as_ref().is_some_and(|o| o.id == self.id) {
            *occupant = None;
            self.hub.talk.active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// What a line holds in the stream and at the speaker, released once.
pub(crate) struct Lease {
    pub(crate) claim: Mutex<Option<Claim>>,
    pub(crate) registration: Mutex<Option<Registration>>,
}

impl Lease {
    pub(crate) fn release(&self) {
        drop(self.registration.lock().unwrap_or_else(PoisonError::into_inner).take());
        drop(self.claim.lock().unwrap_or_else(PoisonError::into_inner).take());
    }
}

/// What a line's consumer entry shows ([`TalkSnapshot`]).
pub(crate) struct TalkInfo {
    pub(crate) source: String,
    pub(crate) input: String,
    pub(crate) speaker: String,
    pub(crate) state: AtomicU8,
    pub(crate) input_stats: Arc<ConsumerStats>,
    pub(crate) out: Arc<ConsumerStats>,
    pub(crate) converter: Mutex<ConverterStats>,
}

impl TalkInfo {
    pub(crate) fn set(&self, state: TalkState) {
        self.state.store(state as u8, Ordering::SeqCst);
    }

    pub(crate) fn state(&self) -> TalkState {
        TalkState::from_u8(self.state.load(Ordering::SeqCst))
    }

    pub(crate) fn snapshot(&self) -> TalkSnapshot {
        TalkSnapshot {
            source: self.source.clone(),
            input: self.input.clone(),
            speaker: self.speaker.clone(),
            state: self.state(),
            packets_out: self.out.frames.load(Ordering::Relaxed),
            bytes_out: self.out.bytes.load(Ordering::Relaxed),
            dropped_out: self.out.dropped.load(Ordering::Relaxed),
            converter: *self.converter.lock().unwrap_or_else(PoisonError::into_inner),
        }
    }
}
