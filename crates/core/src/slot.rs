//! One source of a stream: its demand count and the supervisor that runs its
//! driver while there is demand.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::channel::{Channel, ProducerSink};
use crate::driver::{Declared, SourceDriver, SourceError};
use crate::gate::{GateLink, GatePolicy, MAX_WAIT, Verdict};
use crate::info::SourceState;
use crate::limits::{Limits, LimitsCell};
use crate::media::{MediaKind, TrackInfo};
use crate::publisher::PublisherInfo;
use crate::retry::{Retry, RunEnd};
use crate::spec::SourceSpec;
use crate::want::MediaWant;

#[path = "slot_gap.rs"]
mod gap;

pub(crate) use gap::{GapHub, GapLink};

const WATCHDOG_TICK: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
struct Demand {
    count: usize,
    generation: u64,
    next_run: u64,
    running: Option<(CancellationToken, u64)>,
    /// The task that decides this slot's slate, while demand lasts
    /// ([`gap::control`]).
    gap: Option<CancellationToken>,
    closed: bool,
}

/// Whether a source can serve a wish.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Offer {
    Yes,
    No,
    Unknown,
}

pub(crate) struct Slot {
    pub(crate) spec: SourceSpec,
    driver: Arc<dyn SourceDriver>,
    pub(crate) channel: Arc<Channel>,
    /// Who holds this source's speaker, and what it took when last probed.
    pub(crate) talk: crate::talk_seat::TalkSeat,
    demand: Mutex<Demand>,
    state: watch::Sender<SourceState>,
    /// Failed attempts since the slot was built. A count, not the state: the
    /// state leaves `Retrying` again on the next attempt, and a watcher that
    /// looks between the two would miss the failure.
    failures: watch::Sender<u64>,
    /// Why the last attempt failed, until a run delivers media again: kept
    /// once the source is idle, so an operator can still read it.
    last_error: Mutex<Option<String>>,
    /// The last failed attempt was declined by the peer (`SourceError::Declined`).
    /// Set before `failures` grows, so a watcher that sees the count sees it.
    last_declined: AtomicBool,
    /// The decline last said in the log, until the source delivers: a camera
    /// with no microphone declines its sound transcode for every viewer, and
    /// that is said once, not once per viewer.
    declined_said: Mutex<Option<String>>,
    limits: LimitsCell,
    /// The client that publishes into this source, for a passive one
    /// ([`SourceDriver::passive`]): set once, when it is taken; a client that
    /// leaves leaves its slot behind, the stream gets a new one.
    publisher: OnceLock<PublisherInfo>,
    /// Cancelled when the slot is stopped for good ([`Slot::shutdown`]): the
    /// stream was removed, or its sources were replaced and this one is not
    /// among them. A reader holding the slot resolves its media again.
    retired: CancellationToken,
    /// Its tie to the gate of its stream, when the hub has one
    /// ([`crate::gate`]): set once, before the first demand.
    gate: OnceLock<GateLink>,
    /// Its stream's demand, told to the application's observer when there is
    /// one ([`crate::demand_events`]): set once, before the first demand.
    demand_events: OnceLock<Arc<crate::demand_events::StreamDemand>>,
    /// What it keeps for its slate ([`gap`]).
    gap: gap::SlotGap,
}

impl Slot {
    pub(crate) fn new(
        spec: SourceSpec,
        driver: Arc<dyn SourceDriver>,
        limits: &LimitsCell,
        epoch: Instant,
    ) -> Arc<Self> {
        let (state, _) = watch::channel(SourceState::Idle);
        let (failures, _) = watch::channel(0);
        Arc::new(Self {
            channel: Channel::new(&limits.get(), epoch, spec.to_string()),
            spec,
            driver,
            talk: crate::talk_seat::TalkSeat::default(),
            demand: Mutex::new(Demand::default()),
            state,
            failures,
            last_error: Mutex::new(None),
            last_declined: AtomicBool::new(false),
            declined_said: Mutex::new(None),
            limits: limits.clone(),
            publisher: OnceLock::new(),
            retired: CancellationToken::new(),
            gate: OnceLock::new(),
            demand_events: OnceLock::new(),
            gap: gap::SlotGap::default(),
        })
    }

    /// Ties this source to its hub's slates and its stream's name (the hub,
    /// when it builds it).
    pub(crate) fn bind_gap(&self, link: GapLink) {
        let _ = self.gap.link.set(link);
    }

    /// Tells the slate whether a client holds this passive source: a client
    /// publishing into it ([`crate::Ingest`]). A passive source with none is
    /// away.
    #[cfg_attr(not(test), expect(dead_code, reason = "the ingest lanes call it (F24A5)"))]
    pub(crate) fn set_present(&self, present: bool) {
        self.gap.present.send_if_modified(|current| std::mem::replace(current, present) != present);
    }

    /// The operator's maintenance slate: on, the slate runs whatever the
    /// source does (`GapCause::Forced`); off, it follows the source again.
    #[cfg_attr(not(test), expect(dead_code, reason = "the maintenance route calls it (F24A4)"))]
    pub(crate) fn set_forced(&self, forced: bool) {
        self.gap.forced.send_if_modified(|current| std::mem::replace(current, forced) != forced);
    }

    /// What this source's slate is now, when one runs or the operator set a
    /// maintenance slate on its stream.
    pub(crate) fn gap_snapshot(&self) -> Option<crate::info::GapSnapshot> {
        let running = self.gap.running().filter(|_| self.channel.gap_active());
        let forced = self.gap.link.get().and_then(|link| link.forced());
        if running.is_none() && forced.is_none() {
            return None;
        }
        let counters = &self.channel.counters;
        Some(crate::info::GapSnapshot {
            active: running.is_some(),
            cause: running.map_or(crate::gap::GapCause::Forced, |(cause, _)| cause),
            since: running.map(|(_, since)| since),
            frames: counters.gap_frames.load(Ordering::Relaxed),
            bytes: counters.gap_bytes.load(Ordering::Relaxed),
            runs: counters.gap_runs.load(Ordering::Relaxed),
            forced,
        })
    }

    /// Ties this source to its stream's gate (the hub, when it builds it).
    pub(crate) fn bind_gate(&self, link: GateLink) {
        let _ = self.gate.set(link);
    }

    /// Ties this source to its stream's demand clock (the hub, when it has an
    /// observer).
    pub(crate) fn bind_demand_events(&self, demand: Arc<crate::demand_events::StreamDemand>) {
        let _ = self.demand_events.set(demand);
    }

    /// How long after its last consumer this source stays up: the gate's
    /// close-after time, else the transcode's or the plain idle grace.
    fn idle_grace(&self) -> Duration {
        match self.gated().and_then(|(_, policy)| policy.close_after) {
            Some(close_after) => close_after,
            None if self.driver.transcodes() => self.limits.get().transcode_idle_grace,
            None => self.limits.get().idle_grace,
        }
    }

    /// The gate's say on this source, when its stream is gated.
    fn gated(&self) -> Option<(&GateLink, GatePolicy)> {
        let link = self.gate.get()?;
        let policy = link.policy();
        policy.gated.then_some((link, policy))
    }

    /// Whether a client publishes into this source and nothing runs it.
    pub(crate) fn passive(&self) -> bool {
        self.driver.passive()
    }

    /// Whether this is the source [`crate::Ingest`] added to its stream.
    pub(crate) fn transient(&self) -> bool {
        crate::publisher::is_ingest_spec(&self.spec)
    }

    /// The driver, to build the slot that takes this one's place.
    pub(crate) fn driver(&self) -> Arc<dyn SourceDriver> {
        self.driver.clone()
    }

    /// The client holding a passive source, once there is one.
    pub(crate) fn publisher(&self) -> Option<&PublisherInfo> {
        self.publisher.get()
    }

    /// A client takes this passive source: it is `publishing` from now on.
    pub(crate) fn begin_publishing(&self, info: PublisherInfo) {
        if self.publisher.set(info).is_ok() {
            self.set_state(SourceState::Publishing);
        }
    }

    /// Whether its last failed attempt was declined by the peer: up, and
    /// saying no (a 4XX). A consumer that never got anything from it lets it
    /// go (`Subscription`), as go2rtc tries such a source once per consumer.
    pub(crate) fn declined(&self) -> bool {
        self.last_declined.load(Ordering::SeqCst)
    }

    /// Whether its last attempt was declined and it is waiting to try again:
    /// a consumer that came now would wait for the end of that backoff.
    pub(crate) fn declined_and_waiting(&self) -> bool {
        self.declined() && matches!(*self.state.borrow(), SourceState::Retrying { .. })
    }

    /// Stops the run `run` when nothing demands the source any more: retrying
    /// a source no one reads only runs it again for nothing (a sound transcode
    /// its input declines was run every few seconds through the idle grace).
    /// The next demand starts it at once. Checked and cleared under the demand
    /// lock, so a demand that arrives meanwhile starts a run of its own.
    fn retire_if_unwanted(&self, run: u64) -> bool {
        let mut demand = self.lock();
        if demand.count > 0 || !demand.running.as_ref().is_some_and(|(_, r)| *r == run) {
            return false;
        }
        demand.running = None;
        true
    }

    fn lock(&self) -> MutexGuard<'_, Demand> {
        self.demand.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn state(&self) -> SourceState {
        self.state.borrow().clone()
    }

    fn set_state(&self, state: SourceState) {
        self.state.send_if_modified(|current| {
            let changed = *current != state;
            *current = state;
            changed
        });
    }

    pub(crate) fn demand(&self) -> usize {
        self.lock().count
    }

    /// Its count of failed attempts, as it grows.
    pub(crate) fn watch_failures(&self) -> watch::Receiver<u64> {
        self.failures.subscribe()
    }

    /// Whether the slot was stopped for good.
    pub(crate) fn is_retired(&self) -> bool {
        self.retired.is_cancelled()
    }

    /// Resolves when the slot is stopped for good.
    pub(crate) fn retired_token(&self) -> CancellationToken {
        self.retired.clone()
    }

    /// Whether the source reads this server ([`SourceDriver::local`]).
    pub(crate) fn is_local(&self) -> bool {
        self.driver.local()
    }

    /// The stream whose pictures its source makes again
    /// ([`SourceDriver::remakes`]).
    pub(crate) fn remakes(&self) -> Option<&str> {
        self.driver.remakes()
    }

    /// Why the last attempt failed, unless a run delivered media since.
    pub(crate) fn last_error(&self) -> Option<String> {
        self.last_error.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set_last_error(&self, error: Option<String>) {
        *self.last_error.lock().unwrap_or_else(PoisonError::into_inner) = error;
    }

    /// Failed attempts so far.
    pub(crate) fn failures(&self) -> u64 {
        *self.failures.borrow()
    }

    /// Whether its last attempt failed (it is waiting to retry, or gave up).
    pub(crate) fn has_failed(&self) -> bool {
        failed(&self.state.borrow())
    }

    /// What its driver says of its connection, bounded.
    pub(crate) fn detail(&self) -> Option<crate::info::SourceDetail> {
        self.driver.detail().map(crate::info::SourceDetail::bounded)
    }

    /// Whether it is a transcode ([`SourceDriver::transcodes`]) still on its
    /// way: no failed attempt.
    pub(crate) fn transcode_starting(&self) -> bool {
        self.driver.transcodes() && !self.has_failed()
    }

    /// Whether it is a transcode that declares no codecs: what it carries is
    /// known only from its tracks, which it publishes all at once.
    pub(crate) fn undeclared_transcode(&self) -> bool {
        self.driver.transcodes() && self.driver.declared().is_none()
    }

    /// The source's speaker, when its driver has one.
    pub(crate) fn talker(&self) -> Option<Arc<dyn crate::talk::Talker>> {
        self.driver.talker()
    }

    pub(crate) fn declared(&self) -> Option<Declared> {
        self.driver.declared()
    }

    pub(crate) fn offers(&self, kind: MediaKind, want: &MediaWant) -> Offer {
        let matches = |tracks: &[TrackInfo]| tracks.iter().any(|t| t.kind == kind && want.accepts(t.codec));
        if let Some(tracks) = self.channel.tracks() {
            return if matches(&tracks) { Offer::Yes } else { Offer::No };
        }
        match self.declared() {
            Some(declared) if declared.iter().any(|(k, c)| *k == kind && want.accepts(*c)) => Offer::Yes,
            Some(_) => Offer::No,
            // A source a client publishes into offers what the client sends,
            // which it has not said yet, or nothing: no consumer starts it to
            // find out, nothing would answer.
            None if self.passive() => {
                if self.publisher.get().is_some() {
                    Offer::Unknown
                } else {
                    Offer::No
                }
            }
            // A source nobody has read yet whose stream has a slate of a
            // shape it is sure of (configured tracks, or what the source
            // itself last announced) is answered by that slate, not by the
            // probe deadline.
            None => match self.gap.configured() {
                Some((maker, config))
                    if gap::known_shape(self, &config, maker.as_ref()).is_some_and(|shape| matches(&shape)) =>
                {
                    Offer::Yes
                }
                _ => Offer::Unknown,
            },
        }
    }

    /// Counts one more consumer, starting the source if it is not running.
    pub(crate) fn acquire(self: &Arc<Self>) -> DemandGuard {
        // Before the lock and before the supervisor exists: the event is told
        // before the gate is asked (MediaMTX's order).
        if let Some(events) = self.demand_events.get() {
            events.up();
        }
        let mut demand = self.lock();
        // Before the reader is attached: under a maintenance slate that does not
        // run yet, it is given none of the camera's cached pictures.
        if self.gap.forced_now() {
            self.channel.withhold();
        } else {
            self.channel.release_withheld();
        }
        demand.count += 1;
        demand.generation += 1;
        if demand.count == 1
            && demand.gap.is_none()
            && !demand.closed
            && self.gap.link.get().is_some()
            && let Ok(handle) = Handle::try_current()
        {
            let cancel = CancellationToken::new();
            demand.gap = Some(cancel.clone());
            handle.spawn(gap::control::control(self.clone(), cancel));
        }
        if demand.running.is_none()
            && !demand.closed
            && !self.passive()
            && let Ok(handle) = Handle::try_current()
        {
            let cancel = CancellationToken::new();
            demand.next_run += 1;
            let run = demand.next_run;
            demand.running = Some((cancel.clone(), run));
            // Before the task runs: a caller watching the state must not read
            // the previous run's failure as this one's.
            self.set_state(SourceState::Connecting { attempt: 0 });
            // In the census of `GET /api/stack`: the stream, the run and the
            // scheme, never the address.
            let label = format!(
                "{} run {run} {}",
                self.gap.link.get().map_or("", |link| link.stream_name()),
                self.spec.scheme()
            );
            handle.spawn(crate::tasks::track("source", &label, supervise(self.clone(), cancel, run)));
        }
        DemandGuard { slot: self.clone() }
    }

    fn release(self: &Arc<Self>) {
        // The stream's demand clock first, with the grace this source would
        // wait: when it was the last consumer the `undemand` is armed and,
        // below, told before this source is stopped.
        let undemand =
            self.demand_events.get().and_then(|events| events.down(self.idle_grace()).map(|at| (events, at)));
        let mut demand = self.lock();
        demand.count = demand.count.saturating_sub(1);
        if demand.count == 0
            && let Some(cancel) = demand.gap.take()
        {
            // No one reads: the slate ends at once, with no grace.
            cancel.cancel();
        }
        if demand.count > 0 || self.passive() {
            return;
        }
        let generation = demand.generation;
        drop(demand);
        match Handle::try_current() {
            Ok(handle) => {
                let slot = self.clone();
                let grace = self.idle_grace();
                let undemand = undemand.map(|(events, at)| (events.clone(), at));
                handle.spawn(async move {
                    tokio::time::sleep(grace).await;
                    if let Some((events, at)) = undemand {
                        events.expire(at);
                    }
                    slot.stop_if_idle(generation);
                });
            }
            Err(_) => self.stop_if_idle(generation),
        }
    }

    fn stop_if_idle(&self, generation: u64) {
        let mut demand = self.lock();
        if demand.count == 0
            && demand.generation == generation
            && let Some((cancel, _)) = demand.running.take()
        {
            cancel.cancel();
        }
    }

    /// Stops the source for good: the stream was removed or replaced.
    pub(crate) fn shutdown(&self) {
        self.retired.cancel();
        let mut demand = self.lock();
        demand.closed = true;
        if let Some(cancel) = demand.gap.take() {
            cancel.cancel();
        }
        if let Some((cancel, _)) = demand.running.take() {
            cancel.cancel();
        }
    }

    fn finished(&self, run: u64) {
        let mut demand = self.lock();
        if demand.running.as_ref().is_some_and(|(_, r)| *r == run) {
            demand.running = None;
        }
    }
}

/// One unit of demand on a source; dropping it releases the demand.
pub(crate) struct DemandGuard {
    slot: Arc<Slot>,
}

impl Drop for DemandGuard {
    fn drop(&mut self) {
        self.slot.release();
    }
}

/// A state that says the last attempt failed.
pub(crate) fn failed(state: &SourceState) -> bool {
    matches!(state, SourceState::Retrying { .. } | SourceState::Failed { .. })
}

async fn supervise(slot: Arc<Slot>, cancel: CancellationToken, run: u64) {
    let limits = slot.limits.get();
    let mut retry = Retry::new(&limits, slot.driver.cheap_attempts());
    // Whether a run delivered a frame since this demand began. A source that
    // did is one that works and dropped: it is retried fast, whatever said no.
    let mut delivered = false;
    let mut attempt: u32 = 0;
    let mut failed = false;
    // The retry warning is said at the first failure, when the error
    // changes, then at attempts 2, 4, 8...: a camera down for a day is not
    // 17,000 identical lines. The others are debug.
    let mut warned: Option<String> = None;
    // Whether the gate was asked in this supervisor: it is told when it ends.
    let mut woken = false;
    loop {
        slot.channel.reset();
        let run_cancel = cancel.child_token();
        let gate = match slot.gated() {
            Some((link, _)) => {
                woken = true;
                slot.set_state(SourceState::Waking { attempt });
                wake(link, attempt, &cancel).await
            }
            None => Gate::Go,
        };
        slot.set_state(SourceState::Connecting { attempt });
        let started = Instant::now();
        let outcome = match gate {
            Gate::Cancelled => None,
            Gate::Failed(error) => Some(Err(error)),
            Gate::Go => {
                let driver_run = slot.driver.clone().run(ProducerSink::new(slot.channel.clone()), run_cancel.clone());
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => None,
                    result = driver_run => Some(result),
                    error = watchdog(&slot, &limits, started) => Some(Err(error)),
                }
            }
        };
        run_cancel.cancel();
        let Some(outcome) = outcome else { break };
        let ran = started.elapsed();
        // Before the next attempt's reset forgets it: what the slate's task
        // reads of a run that delivered and ended.
        let last_frame = slot.channel.last_frame();
        if let Some(at) = last_frame {
            slot.gap.note_delivery(at);
        }
        let run_delivered = last_frame.is_some();
        let healthy = run_delivered && ran >= limits.healthy_after;
        if run_delivered {
            delivered = true;
            if healthy {
                retry.reset();
                attempt = 0;
            }
        }
        attempt = attempt.saturating_add(1);
        let error = outcome.err().unwrap_or(SourceError::Ended);
        let declined = matches!(error, SourceError::Declined(_));
        slot.last_declined.store(declined, Ordering::SeqCst);
        slot.failures.send_modify(|n| *n = n.saturating_add(1));
        slot.set_last_error(Some(error.to_string()));
        slot.gap.note_error(Some(&error));
        if !error.is_retryable() {
            tracing::warn!(source = %slot.spec, %error, "source failed and will not be retried");
            slot.set_state(SourceState::Failed { error: error.to_string() });
            failed = true;
            break;
        }
        let delay = retry.delay(&error, RunEnd { delivered: run_delivered, healthy, ever_delivered: delivered, ran });
        let text = error.to_string();
        let delay_ms = delay.as_millis() as u64;
        if declined {
            // Not a fault of this server or of the camera's picture: the
            // input is up and says no (a sound transcode of a camera with no
            // microphone, openIVR's de-duplicated sound for a sound it cannot
            // take). Its consumers go on without it; said once per source
            // until it delivers, at info, and readable in `sources[].error`.
            let mut said = slot.declined_said.lock().unwrap_or_else(PoisonError::into_inner);
            if said.as_deref() == Some(text.as_str()) {
                tracing::debug!(source = %slot.spec, attempt, delay_ms, %error, "source declined by its input");
            } else {
                tracing::info!(source = %slot.spec, attempt, delay_ms, %error, "source declined by its input");
                *said = Some(text.clone());
            }
        } else if warned.as_deref() != Some(text.as_str()) || attempt.is_power_of_two() {
            tracing::warn!(source = %slot.spec, attempt, delay_ms, %error, "source stopped, retrying");
            warned = Some(text);
        } else {
            tracing::debug!(source = %slot.spec, attempt, delay_ms, %error, "source stopped, retrying");
        }
        slot.set_state(SourceState::Retrying { attempt, error: error.to_string() });
        if slot.retire_if_unwanted(run) {
            break;
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            () = tokio::time::sleep(delay) => {}
        }
        if slot.retire_if_unwanted(run) {
            break;
        }
    }
    slot.channel.reset();
    if !failed {
        slot.set_state(SourceState::Idle);
    }
    slot.finished(run);
    if woken && let Some(link) = slot.gate.get() {
        link.gate.after_stop(link.ctx(attempt));
    }
}

/// What the gate said of an attempt.
enum Gate {
    Go,
    Failed(SourceError),
    /// The demand went or the stream closed while the gate was asked.
    Cancelled,
}

/// Asks the gate before an attempt: held, not failed, while it answers; at
/// most [`MAX_WAIT`]; dropped (and so cancelled) with the demand.
async fn wake(link: &GateLink, attempt: u32, cancel: &CancellationToken) -> Gate {
    let asked = tokio::time::timeout(MAX_WAIT, link.gate.before_start(link.ctx(attempt)));
    tokio::select! {
        biased;
        () = cancel.cancelled() => Gate::Cancelled,
        answer = asked => match answer {
            Ok(Verdict::Go) => Gate::Go,
            Ok(Verdict::Fail(text)) => Gate::Failed(SourceError::Unreachable(text)),
            Err(_) => Gate::Failed(SourceError::Unreachable("the gate did not answer in time".to_owned())),
        },
    }
}

async fn watchdog(slot: &Slot, limits: &Limits, started: Instant) -> SourceError {
    let stall_timeout = slot.driver.stall_timeout().unwrap_or(limits.stall_timeout);
    let connect_timeout =
        limits.connect_timeout.max(stall_timeout).max(slot.driver.start_timeout().unwrap_or_default());
    let mut tick = tokio::time::interval(WATCHDOG_TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut running = false;
    // A source that reads this server is silent when its input is, which is
    // judged where it is read: restarting the reader (an FFmpeg) only makes it
    // probe again once its input is back.
    let judged = !slot.driver.local();
    let mut said = None;
    loop {
        tick.tick().await;
        match slot.channel.last_frame() {
            None if started.elapsed() >= connect_timeout => return SourceError::NoMedia,
            None => {}
            Some(at) => {
                if !running {
                    running = true;
                    slot.set_state(SourceState::Running);
                    slot.set_last_error(None);
                    slot.gap.note_error(None);
                    *slot.declined_said.lock().unwrap_or_else(PoisonError::into_inner) = None;
                }
                let (silence, longest) = if judged {
                    slot.channel.silence_after(limits.silence_floor, stall_timeout)
                } else {
                    (stall_timeout, None)
                };
                if let Some(longest) = longest
                    && said != Some(silence)
                {
                    tracing::debug!(
                        source = %slot.spec,
                        longest_gap_ms = longest.as_millis() as u64,
                        silence_ms = silence.as_millis() as u64,
                        "silence judged from the source's own cadence"
                    );
                    said = Some(silence);
                }
                let silent = at.elapsed();
                if silent >= silence {
                    return match longest {
                        Some(longest) if silence < stall_timeout => SourceError::Silent {
                            silent_ms: silent.as_millis() as u64,
                            allowed_ms: silence.as_millis() as u64,
                            longest_gap_ms: longest.as_millis() as u64,
                        },
                        _ => SourceError::Stalled,
                    };
                }
            }
        }
    }
}
