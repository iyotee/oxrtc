//! The slate's side of a channel (F24A1, `docs/ARCHITECTURE.md`, "Gap filler").
//!
//! While a slot is away, a generator publishes into the channel the driver
//! publishes into: [`Channel::gap_begin`] tells consumers the slate's tracks,
//! [`Channel::gap_publish`] delivers its frames through the same queues, cached
//! group of pictures and timelines, and the driver's own `set_tracks` and
//! `publish` are held until its first video keyframe (its first frame when it
//! has no video), when the slate stops, the source's tracks are told and its
//! frames follow. The slate is never the source's: `last_frame`, the cadence,
//! the picture rate, the keyframe lateness, `frames`, `bytes` and `rejected`
//! never see one of its frames, so a dead camera cannot look healthy.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::time::Instant;

use super::{Channel, Inner, Item};
use crate::error::PublishError;
use crate::frame::{Frame, validate_avcc};
use crate::gap::{CUTOVER_MAX_AGE, CUTOVER_MAX_BYTES, CUTOVER_NO_KEYFRAME};
use crate::media::{MediaKind, TrackInfo};

/// A sound frame held for a cutover is delivered after it only if it arrived
/// within this long before the keyframe it waited for: older sound would play
/// ahead of the picture.
const HELD_LEAD: Duration = Duration::from_millis(250);

/// The latest time a slate's track was given and how long its pictures last.
#[derive(Debug, Clone, Copy)]
struct Tail {
    /// On the timeline, in the track's clock.
    last: i64,
    /// The step between the last two frames, 0 until there are two.
    step: i64,
    rate: u32,
}

/// What a channel keeps while a slate runs.
#[derive(Debug)]
pub(super) struct GapState {
    /// The source's latest track list: the one it announced before the slate
    /// began on this connection, or the one it announced since.
    live_tracks: Option<Vec<TrackInfo>>,
    /// When the source first spoke (tracks or a frame) during the slate.
    live_since: Option<Instant>,
    /// The sound the source sent while the slate ran, bounded in bytes and in
    /// age ([`CUTOVER_MAX_BYTES`], [`CUTOVER_MAX_AGE`]): the picture's frames
    /// before a keyframe are of no use and are not kept.
    held: VecDeque<Frame>,
    held_bytes: usize,
    /// How many frames have left the front of `held` since it was last
    /// cleared: with `pending_at`, which frame the held keyframe is.
    popped: u64,
    /// The count `popped` has when the held keyframe falls out of the bound.
    pending_at: u64,
    /// The slate runs at least until then ([`GapConfig::min_slate`](crate::GapConfig)):
    /// a source that comes back sooner waits, its first keyframe held with
    /// what follows it, and the cutover is made by the first frame after.
    min_until: Option<Instant>,
    /// When the source's first keyframe (or first frame, with no video) was
    /// held for `min_until`; what follows it is held too.
    pending: Option<Instant>,
    /// When the slate began: its frames are dated from here, whatever the
    /// moment the generator was polled (every track of the slate shares this
    /// origin, so a sound and its picture start together and a cutover keeps
    /// them in step).
    origin: Instant,
    /// Where each track of the slate has got to.
    tail: Vec<Option<Tail>>,
    /// The operator's maintenance slate: the source's frames do not end it
    /// (they are not kept either), only the operator lifting it lets the
    /// source's next keyframe do so.
    forced: bool,
}

impl GapState {
    /// When the slate's last pictures have run their course, counted from
    /// the hub's epoch: its latest frame's time plus the step the slate
    /// kept (a picture lasts until the next would have come; 40 ms when
    /// there was only one). `None` when no frame was published.
    fn end(&self) -> Option<Duration> {
        let rated = |tail: &Tail| {
            let step = tail.step.max(i64::from(tail.rate / 25));
            crate::timeline::duration(tail.last.saturating_add(step), tail.rate)
        };
        self.tail.iter().flatten().map(rated).max()
    }

    fn hold(&mut self, frame: Frame, now: Instant) {
        self.held_bytes = self.held_bytes.saturating_add(frame.data.len());
        self.held.push_back(frame);
        while self.held_bytes > CUTOVER_MAX_BYTES
            || self.held.front().is_some_and(|front| now.saturating_duration_since(front.received) > CUTOVER_MAX_AGE)
        {
            match self.held.pop_front() {
                Some(gone) => {
                    self.held_bytes = self.held_bytes.saturating_sub(gone.data.len());
                    self.popped = self.popped.saturating_add(1);
                }
                None => break,
            }
        }
        if self.pending.is_some() && self.popped > self.pending_at {
            // The keyframe waited for fell out of the bound (the sound that
            // aged before it does not count): the cutover waits for the next one.
            self.held.clear();
            self.held_bytes = 0;
            self.pending = None;
        }
    }

    /// Whether the minimum length of the slate has not passed yet.
    fn waiting(&self, now: Instant) -> bool {
        self.min_until.is_some_and(|until| now < until)
    }

    fn forget_source(&mut self) {
        self.live_tracks = None;
        self.live_since = None;
        self.pending = None;
        self.held.clear();
        self.held_bytes = 0;
    }
}

impl Inner {
    /// The source announced a track list while a slate runs: held.
    pub(super) fn hold_tracks(&mut self, tracks: Vec<TrackInfo>) {
        if let Some(gap) = &mut self.gap {
            gap.forget_source();
            gap.live_since = Some(Instant::now());
            gap.live_tracks = Some(tracks);
        }
    }

    /// A new attempt of the source while the slate runs: what the last
    /// connection said and held goes, the slate stays.
    pub(super) fn reset_beside_gap(&mut self) {
        self.last_frame = None;
        self.lateness = None;
        let mut cadence = std::mem::take(&mut self.cadence);
        cadence.restart();
        self.cadence = cadence;
        let mut picture_rate = std::mem::take(&mut self.picture_rate);
        picture_rate.restart();
        self.picture_rate = picture_rate;
        if let Some(gap) = &mut self.gap {
            gap.forget_source();
        }
    }

    /// No track list and no cached group: a channel nobody has spoken into.
    fn clear_tracks(&mut self) {
        self.tracks = None;
        self.track_frames.clear();
        self.gop_track = None;
        self.gop.clear();
        self.gop_bytes = 0;
        self.gop_open = false;
        self.group_bytes = 0;
        self.last_group_bytes = 0;
        self.lateness = None;
    }
}

impl Channel {
    /// Whether a slate runs.
    pub(crate) fn gap_active(&self) -> bool {
        self.lock().gap.is_some()
    }

    /// Starts a slate with `tracks`: consumers are told them, the cached group
    /// is the slate's. Refused when one runs already.
    #[cfg(test)]
    pub(crate) fn gap_begin(&self, tracks: Vec<TrackInfo>) -> Result<(), PublishError> {
        self.gap_begin_for(tracks, Duration::ZERO)
    }

    /// [`Self::gap_begin`] for a slate that runs at least `min` before a
    /// source that came back takes over ([`GapConfig::min_slate`](crate::GapConfig)).
    #[cfg(test)]
    pub(crate) fn gap_begin_for(&self, tracks: Vec<TrackInfo>, min: Duration) -> Result<(), PublishError> {
        self.gap_begin_with(tracks, min, false)
    }

    /// [`Self::gap_begin_for`] for a maintenance slate when `forced`: the
    /// source's frames do not end it ([`Self::gap_force`]).
    pub(crate) fn gap_begin_with(
        &self,
        tracks: Vec<TrackInfo>,
        min: Duration,
        forced: bool,
    ) -> Result<(), PublishError> {
        if tracks.is_empty() {
            return Err(PublishError::InvalidTracks("no track"));
        }
        if tracks.len() > self.max_tracks {
            return Err(PublishError::InvalidTracks("too many tracks"));
        }
        let tracks: Arc<[TrackInfo]> = tracks.into();
        let mut inner = self.lock();
        if inner.gap.is_some() {
            return Err(PublishError::InvalidTracks("a slate is already running"));
        }
        let live_tracks = inner.tracks.as_ref().map(|tracks| tracks.to_vec());
        let min_until = (!min.is_zero()).then(|| Instant::now() + min);
        inner.withheld = false;
        inner.gap = Some(GapState {
            live_tracks,
            live_since: None,
            held: VecDeque::new(),
            held_bytes: 0,
            popped: 0,
            pending_at: 0,
            min_until,
            pending: None,
            origin: Instant::now(),
            tail: vec![None; tracks.len()],
            forced,
        });
        inner.timelines.restart();
        inner.install_tracks(tracks.clone(), false);
        self.counters.gap_runs.fetch_add(1, Ordering::Relaxed);
        self.tracks_tx.send_replace(Some(tracks));
        Ok(())
    }

    /// Publishes a frame of the slate (its `pts` in the track's own clock).
    /// `Ok(false)`: no slate runs any more (the source took over), the frame
    /// is dropped and the generator may stop. A slate's refused frame never
    /// counts as the source's `rejected`.
    pub(crate) fn gap_publish(&self, frame: Frame) -> Result<bool, PublishError> {
        self.check_size(&frame)?;
        let mut inner = self.lock();
        if inner.gap.is_none() {
            return Ok(false);
        }
        let size = frame.data.len();
        let mut frame = frame;
        let origin = inner.gap.as_ref().map_or_else(Instant::now, |gap| gap.origin);
        if let Some(track) = inner.tracks.as_ref().and_then(|tracks| tracks.get(usize::from(frame.track))) {
            // Dated from the slate's origin, not from the poll that made it.
            let now = Instant::now();
            frame.received = origin
                .checked_add(crate::timeline::duration(frame.pts, track.clock_rate))
                .map_or(now, |at| at.min(now));
        }
        let (frame, rate) = self.admit(&mut inner, frame)?;
        if let Some(tail) = inner.gap.as_mut().and_then(|gap| gap.tail.get_mut(usize::from(frame.track))) {
            let step = tail.as_ref().map_or(0, |old| {
                let step = frame.pts.saturating_sub(old.last);
                if step > 0 { step } else { old.step }
            });
            *tail = Some(Tail { last: frame.pts, step, rate });
        }
        self.counters.gap_frames.fetch_add(1, Ordering::Relaxed);
        self.counters.gap_bytes.fetch_add(size as u64, Ordering::Relaxed);
        inner.deliver(&Item::Frame(frame));
        Ok(true)
    }

    /// Stops the slate now (the generator is stopped by whoever asks): the
    /// source's tracks are told when it has spoken on this connection, and
    /// its frames follow; else the channel goes back to what it is with no
    /// source. Nothing when no slate runs.
    pub(crate) fn gap_end(&self) {
        let mut inner = self.lock();
        self.finish_gap(&mut inner, None, false);
    }

    /// Whether the source has spoken (announced tracks) since the slate began.
    pub(crate) fn gap_source_spoke(&self) -> bool {
        self.lock().gap.as_ref().is_some_and(|gap| gap.live_tracks.is_some())
    }

    /// The operator's maintenance slate is set and its slate has not begun: the
    /// cached group is the camera's, and is not for a reader that arrives now,
    /// nor is what the source sends next. The slate's start ends this, or
    /// [`Self::release_withheld`] when the maintenance is lifted first. While a
    /// slate runs, it changes nothing (the slate's own rules hold).
    pub(crate) fn withhold(&self) {
        let mut inner = self.lock();
        if inner.gap.is_none() {
            inner.withheld = true;
            inner.gop.clear();
            inner.gop_bytes = 0;
            inner.gop_open = false;
        }
    }

    /// The maintenance slate was lifted: the source's frames are the readers' again.
    pub(crate) fn release_withheld(&self) {
        self.lock().withheld = false;
    }

    /// Tells the slate that runs whether it is the operator's maintenance
    /// slate: while it is, the source's frames neither end it nor are kept;
    /// once it is not, the source's next keyframe takes over as from any
    /// slate (or, as from any, its first frame after 3 s with a discontinuity).
    pub(crate) fn gap_force(&self, forced: bool) {
        let mut inner = self.lock();
        if let Some(gap) = inner.gap.as_mut()
            && gap.forced != forced
        {
            gap.forced = forced;
            // The wait for a keyframe counts from now, not from the first
            // frame the maintenance slate set aside.
            gap.live_since = None;
        }
    }

    /// Makes the cutover a source held for the slate's minimum length, once the
    /// minimum has passed: the slate's controller calls it at that moment, so a
    /// source that sends nothing more still takes over.
    pub(crate) fn gap_release(&self) {
        let mut inner = self.lock();
        let due = inner.gap.as_ref().and_then(|gap| gap.pending.filter(|_| !gap.waiting(Instant::now())));
        if let Some(trigger) = due {
            self.finish_gap(&mut inner, Some(trigger), false);
        }
    }

    /// When the slate may first give way to a source that is waiting for it.
    pub(crate) fn gap_min_until(&self) -> Option<Instant> {
        self.lock().gap.as_ref().and_then(|gap| gap.min_until)
    }

    /// A frame of the source while the slate runs (it counts as the source's
    /// life, `last_frame` and cadence, but not as a delivered frame): held (sound), dropped
    /// (picture before its keyframe), or the cutover: at its first video
    /// keyframe, at its first frame when it has no video, and after
    /// [`CUTOVER_NO_KEYFRAME`] at its first frame whatever it is, with a
    /// discontinuity.
    pub(super) fn publish_beside_gap(&self, inner: &mut Inner, frame: Frame) -> Result<(), PublishError> {
        let now = Instant::now();
        let Some(gap) = inner.gap.as_mut() else { return self.publish_live(inner, frame) };
        let live = gap.live_tracks.as_ref().ok_or(PublishError::NoTracks)?;
        let info = live.get(usize::from(frame.track)).ok_or(PublishError::UnknownTrack(frame.track))?;
        if info.codec.is_nal_based() {
            validate_avcc(&frame.data)?;
        }
        let kind = info.kind;
        let has_video = live.iter().any(|track| track.kind == MediaKind::Video);
        let since = *gap.live_since.get_or_insert(now);
        // The source is alive, even if what it sends waits for a keyframe: the
        // watchdog must not restart a source that is delivering, and its
        // cadence goes on.
        inner.last_frame = Some(now);
        inner.cadence.frame(now);
        if gap.forced {
            return Ok(());
        }
        let on_keyframe = kind == MediaKind::Video && frame.keyframe;
        let cut = on_keyframe || !has_video;
        if let Some(trigger) = gap.pending {
            // The source's keyframe is held for the slate's minimum length:
            // what follows it is held too, and the first frame after the
            // minimum makes the cutover from the held keyframe on.
            if gap.waiting(now) {
                gap.hold(frame, now);
                return Ok(());
            }
            self.finish_gap(inner, Some(trigger), false);
            return self.publish_live(inner, frame);
        }
        if cut && gap.waiting(now) {
            gap.pending = Some(frame.received);
            gap.pending_at = gap.popped.saturating_add(gap.held.len() as u64);
            gap.hold(frame, now);
            return Ok(());
        }
        let late = !cut && now.saturating_duration_since(since) >= CUTOVER_NO_KEYFRAME;
        if cut || late {
            self.finish_gap(inner, Some(frame.received), late);
            return self.publish_live(inner, frame);
        }
        if kind != MediaKind::Video {
            gap.hold(frame, now);
        }
        Ok(())
    }

    /// Ends the slate: the source's tracks (when it has spoken) are installed
    /// and told, a discontinuity follows when `skipped`, and the sound held
    /// within [`HELD_LEAD`] of `trigger` (the arrival of the frame that ends
    /// the slate) is delivered. Without a source's tracks the channel is
    /// emptied, as after [`Channel::reset`].
    fn finish_gap(&self, inner: &mut Inner, trigger: Option<Instant>, skipped: bool) {
        let Some(gap) = inner.gap.take() else { return };
        let end = gap.end();
        inner.timelines.restart();
        let Some(live) = gap.live_tracks else {
            inner.clear_tracks();
            self.tracks_tx.send_replace(None);
            return;
        };
        let live: Arc<[TrackInfo]> = live.into();
        inner.install_tracks(live.clone(), true);
        if let Some(end) = end {
            // The slate's last picture is let to run its course: the source
            // starts after it (at most MAX_FINISH after the wall clock).
            inner.timelines.finish_after(end);
        }
        if skipped {
            inner.deliver(&Item::Discontinuity);
        }
        self.tracks_tx.send_replace(Some(live));
        for held in gap.held {
            let recent = trigger.is_some_and(|at| at.saturating_duration_since(held.received) <= HELD_LEAD);
            if recent && self.publish_live(inner, held).is_err() {
                self.reject();
            }
        }
    }
}

#[cfg(test)]
#[path = "channel_gap_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "channel_gap_cutover_tests.rs"]
mod cutover_tests;

#[cfg(test)]
#[path = "channel_gap_model_tests.rs"]
mod model_tests;
