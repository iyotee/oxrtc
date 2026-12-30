//! The task that starts and stops a slot's slate (F24A2): while there is demand
//! on a slot whose stream has a slate configured, it watches the supervisor's
//! facts, starts the generator when the source is away (3.4 item 1 of the plan:
//! `connect`, `after`, `quiet`, at once for a source that cannot be read or a
//! maintenance slate), publishes its frames into the slot's channel, and
//! stops it when the channel cuts over to the source, when demand reaches 0 or
//! when the stream loses its slate configuration.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{Counted, GapLink, shape};
use crate::frame::Frame;
use crate::gap::{GapCause, GapConfig, GapFrame, GapMaker, GapRequest, GapRun};
use crate::info::SourceState;
use crate::media::TrackInfo;
use crate::slot::Slot;

/// A generator that has nothing due is asked again after this at the least,
/// and after this at the most: a generator that lies about `next_due` cannot
/// make the task spin or sleep for good.
const POLL_MIN: Duration = Duration::from_millis(5);
const POLL_MAX: Duration = Duration::from_secs(1);
/// A slate refused for want of a place is asked again after this.
const LIMIT_RETRY: Duration = Duration::from_secs(1);
/// Frames taken from one poll of a generator, at most.
pub(super) const MAX_FRAMES_PER_POLL: usize = 1024;

/// What the supervisor shows, as the task has seen it since its demand began.
pub(super) struct Facts {
    pub(super) epoch: Instant,
    /// The source had failed since its last good delivery when demand began.
    pub(super) known_failing: bool,
    /// The last time the source was seen delivering (or present).
    pub(super) last_good: Option<Instant>,
    /// When its run was seen to end or fail, until it delivers again.
    pub(super) down_since: Option<Instant>,
    /// It stopped for a reason retrying cannot fix.
    pub(super) fatal: bool,
    pub(super) forced: bool,
    pub(super) cause: Option<GapCause>,
    pub(super) seen_failures: u64,
    was_present: bool,
}

impl Facts {
    pub(super) fn new(slot: &Slot, now: Instant) -> Self {
        Self {
            epoch: now,
            known_failing: slot.last_error().is_some(),
            last_good: None,
            down_since: None,
            fatal: false,
            forced: false,
            cause: None,
            seen_failures: slot.failures(),
            was_present: false,
        }
    }

    fn observe(&mut self, slot: &Slot, now: Instant) {
        let failures = slot.failures();
        if failures > self.seen_failures {
            self.seen_failures = failures;
            // The first failure since it last delivered: the ones that follow
            // do not start the wait again.
            self.down_since.get_or_insert(now);
        }
        if slot.passive() {
            let present = *slot.gap.present.borrow();
            if present != self.was_present {
                self.was_present = present;
                if present {
                    self.last_good = Some(now);
                    self.down_since = None;
                } else {
                    self.down_since.get_or_insert(now);
                }
            }
        }
        // A run that delivered and ended since the demand began counts as
        // seen delivering, though the channel forgot its frames.
        if let Some(at) = slot.gap.last_delivery().filter(|at| *at >= self.epoch)
            && self.last_good.is_none_or(|good| at > good)
        {
            self.last_good = Some(at);
        }
        if let Some(at) = slot.channel.last_frame() {
            if self.last_good.is_none_or(|good| at > good) {
                self.last_good = Some(at);
            }
            if self.down_since.is_some_and(|down| at > down) {
                self.down_since = None;
            }
        }
        self.fatal = matches!(slot.state(), SourceState::Failed { .. });
        self.forced = slot.gap.forced_now();
        self.cause = slot.gap.last_cause();
    }

    /// Why the slate says the source is away.
    pub(super) fn cause(&self) -> GapCause {
        if self.forced {
            GapCause::Forced
        } else if let Some(cause) = self.cause {
            cause
        } else if self.last_good.is_none() {
            GapCause::Connecting
        } else {
            GapCause::Away
        }
    }
}

/// What the facts say of the source.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Away, since then.
    Away(Instant),
    /// Not away; look again then (or when a fact changes).
    Wait(Option<Instant>),
}

/// Whether a source is away (3.4 item 1): at once when forced or when it
/// stopped for good; after `after` from the moment its run was seen to end or
/// fail; after `connect` from the demand when it never delivered (after
/// `after` when it was known to be failing as the demand began); after
/// `quiet` without a frame while it lives.
pub(super) fn decide(facts: &Facts, config: &GapConfig, quiet: Duration, now: Instant) -> Verdict {
    if facts.forced || facts.fatal {
        return Verdict::Away(facts.down_since.unwrap_or(facts.epoch));
    }
    let (since, due) = match (facts.last_good, facts.down_since) {
        (None, _) => {
            let wait = if facts.known_failing { config.after } else { config.connect };
            (facts.epoch, Some(facts.epoch + wait))
        }
        (Some(good), Some(down)) => (good, Some(down + config.after)),
        (Some(good), None) => (good, Some(good + quiet)),
    };
    match due {
        Some(due) if now >= due => Verdict::Away(since),
        due => Verdict::Wait(due),
    }
}

/// A slate running.
struct Active {
    run: Box<dyn GapRun>,
    /// What the slate carries, to tell a change of shape when the source takes over.
    shape: Vec<TrackInfo>,
    opened: Instant,
    cause: GapCause,
    /// When the source went away, on the wall clock.
    since: SystemTime,
    _counted: Counted,
}

impl Active {
    /// Publishes what the generator has due. `false`: the channel has no
    /// slate any more (the source took over).
    fn pump(&mut self, slot: &Slot) -> bool {
        let mut out: Vec<GapFrame> = Vec::new();
        self.run.poll(self.opened.elapsed(), &mut out);
        out.truncate(MAX_FRAMES_PER_POLL);
        for frame in out {
            match slot.channel.gap_publish(Frame::new(frame.track, frame.pts, frame.keyframe, frame.data)) {
                Ok(true) => {}
                Ok(false) => return false,
                Err(error) => tracing::debug!(source = %slot.spec, %error, "a frame of the slate was refused"),
            }
        }
        true
    }

    /// When the generator is next due.
    fn wake(&self) -> Instant {
        let due = self.run.next_due().clamp(self.opened.elapsed() + POLL_MIN, self.opened.elapsed() + POLL_MAX);
        self.opened + due
    }
}

/// What a start attempt came to.
enum Start {
    Began(Active),
    /// Today's behaviour for this outage: no maker, a refusal, the limit.
    Not(Option<Instant>),
}

fn start(
    slot: &Slot,
    link: &GapLink,
    (maker, config): &(Arc<dyn GapMaker>, Arc<GapConfig>),
    facts: &Facts,
    since: Instant,
    now: Instant,
) -> Start {
    let said = |text: &str| {
        if !slot.gap.said.swap(true, Ordering::SeqCst) {
            tracing::warn!(stream = %link.stream, source = %slot.spec, "{text}");
        }
    };
    let Some(counted) = link.hub.count(config.max_active) else {
        said("slate not made: as many slates run as always_available.max_active allows");
        return Start::Not(Some(now + LIMIT_RETRY));
    };
    let shape = shape(slot, config, maker.as_ref());
    if shape.is_empty() {
        said("slate not made: it cannot make any of the source's tracks");
        return Start::Not(None);
    }
    let cause = facts.cause();
    let mut wall =
        SystemTime::now().checked_sub(now.saturating_duration_since(since)).unwrap_or(SystemTime::UNIX_EPOCH);
    if cause == GapCause::Forced
        && let Some(forced) = link.hub.forced(&link.stream)
    {
        // A maintenance slate counts from the moment it was set.
        wall = forced.since;
    }
    let request = GapRequest { stream: link.stream.clone(), cause, shape, since: wall, config: config.clone() };
    let run = match maker.open(&request) {
        Ok(run) => run,
        Err(error) => {
            said(&format!("slate not made: {error}"));
            return Start::Not(None);
        }
    };
    if let Err(error) = slot.channel.gap_begin_with(run.tracks(), config.min_slate, facts.forced) {
        said(&format!("slate not started: {error}"));
        return Start::Not(None);
    }
    slot.gap.said.store(false, Ordering::SeqCst);
    tracing::info!(stream = %link.stream, cause = cause.name(), "stream is offline: slate started");
    Start::Began(Active { shape: run.tracks(), run, opened: now, cause, since: wall, _counted: counted })
}

/// Runs until `cancel`: the demand on the slot ended, or the slot was stopped.
pub(in crate::slot) async fn control(slot: Arc<Slot>, cancel: CancellationToken) {
    let Some(link) = slot.gap.link.get().cloned() else { return };
    let mut versions = link.hub.subscribe();
    let mut state = slot.state.subscribe();
    let mut failures = slot.failures.subscribe();
    let mut present = slot.gap.present.subscribe();
    let mut forced = slot.gap.forced.subscribe();
    let mut facts = Facts::new(&slot, Instant::now());
    let mut active: Option<Active> = None;
    // This outage is not given a slate (a refusal): until it ends or the
    // configuration changes.
    let mut blocked = false;
    slot.gap.said.store(false, Ordering::SeqCst);
    loop {
        let now = Instant::now();
        facts.observe(&slot, now);
        if !facts.forced {
            slot.channel.release_withheld();
        }
        let setup = link.setup();
        let mut wake: Option<Instant> = None;
        if let Some(running) = active.as_mut() {
            slot.channel.gap_release();
            // A maintenance slate the operator set or lifted: the source's
            // frames end it only once it is lifted, at its next keyframe (it
            // says "maintenance" until then); when the source has not spoken
            // and is not away, lifting ends it at once.
            slot.channel.gap_force(facts.forced);
            let handing_back = running.cause == GapCause::Forced && !facts.forced && slot.channel.gap_source_spoke();
            let lifted = running.cause == GapCause::Forced
                && !facts.forced
                && !handing_back
                && setup.as_ref().is_some_and(|(_, config)| {
                    let quiet = config.quiet.unwrap_or_else(|| default_quiet(&slot));
                    matches!(decide(&facts, config, quiet, now), Verdict::Wait(_))
                });
            // (A maintenance slate of a stream with no section of its own has
            // no configuration once lifted: it is handed back all the same.)
            if (setup.is_none() && !handing_back) || lifted || !slot.channel.gap_active() {
                if slot.channel.gap_active() {
                    slot.channel.gap_end();
                }
                tracing::info!(stream = %link.stream, "stream is online: slate stopped");
                tell_shape(&slot, &link, &running.shape);
                active = None;
            } else {
                let cause = if handing_back { GapCause::Forced } else { facts.cause() };
                if cause != running.cause {
                    running.cause = cause;
                    running.run.update(cause, SystemTime::now());
                }
                if running.pump(&slot) {
                    // A source held for the minimum takes over when it passes.
                    let release = slot.channel.gap_min_until().filter(|until| *until > now);
                    wake = Some(release.map_or(running.wake(), |until| until.min(running.wake())));
                } else {
                    tell_shape(&slot, &link, &running.shape);
                    active = None;
                }
            }
        }
        if active.is_none()
            && let Some(setup) = setup
        {
            let (_, config) = &setup;
            let quiet = config.quiet.unwrap_or_else(|| default_quiet(&slot));
            match decide(&facts, config, quiet, now) {
                Verdict::Away(since) if !blocked => match start(&slot, &link, &setup, &facts, since, now) {
                    Start::Began(mut began) => {
                        began.pump(&slot);
                        wake = Some(began.wake());
                        active = Some(began);
                    }
                    Start::Not(retry) => {
                        blocked = retry.is_none();
                        wake = retry;
                    }
                },
                Verdict::Away(_) => {}
                Verdict::Wait(due) => {
                    blocked = false;
                    wake = due;
                }
            }
        }
        slot.gap.set_running(active.as_ref().map(|running| (running.cause, running.since)));
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            _ = state.changed() => {}
            _ = failures.changed() => {}
            _ = present.changed() => {}
            _ = forced.changed() => {}
            changed = versions.changed() => {
                blocked = false;
                if changed.is_err() {
                    break;
                }
            }
            () = sleep_until(wake) => {}
        }
    }
    if active.is_some() && slot.channel.gap_active() {
        slot.channel.gap_end();
    }
    slot.gap.set_running(None);
}

/// Says in the log, once, that the source that took over from the slate is of
/// another shape than the slate was (`tracks changed from the slate (h264 ->
/// h265)`): each consumer was told by the track list itself.
fn tell_shape(slot: &Slot, link: &GapLink, slate: &[TrackInfo]) {
    let Some(live) = slot.channel.tracks() else { return };
    if let Some(change) = slot.gap.shape_change(slate, &live) {
        tracing::info!(stream = %link.stream, "tracks changed from the slate ({change})");
    }
}

/// How long a live source may be silent before its slate: the larger of 2 s
/// and four times the longest gap its cadence showed, never more than its
/// stall timeout (the watchdog restarts it later than that).
fn default_quiet(slot: &Slot) -> Duration {
    let limits = slot.limits.get();
    let ceiling = slot.driver.stall_timeout().unwrap_or(limits.stall_timeout);
    slot.channel.silence_after(Duration::from_secs(2), ceiling).0
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}
