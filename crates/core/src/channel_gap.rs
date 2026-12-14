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
}

impl GapState {
    fn hold(&mut self, frame: Frame, now: Instant) {
        self.held_bytes = self.held_bytes.saturating_add(frame.data.len());
        self.held.push_back(frame);
        while self.held_bytes > CUTOVER_MAX_BYTES
            || self.held.front().is_some_and(|front| now.saturating_duration_since(front.received) > CUTOVER_MAX_AGE)
        {
            match self.held.pop_front() {
                Some(dropped) => self.held_bytes = self.held_bytes.saturating_sub(dropped.data.len()),
                None => break,
            }
        }
    }

    fn forget_source(&mut self) {
        self.live_tracks = None;
        self.live_since = None;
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

// The slot's controller (F24A2) is what calls the four methods below; until it
// lands only the tests do.
#[cfg_attr(not(test), expect(dead_code, reason = "called by the controller of F24A2"))]
impl Channel {
    /// Whether a slate runs.
    pub(crate) fn gap_active(&self) -> bool {
        self.lock().gap.is_some()
    }

    /// Starts a slate with `tracks`: consumers are told them, the cached group
    /// is the slate's. Refused when one runs already.
    pub(crate) fn gap_begin(&self, tracks: Vec<TrackInfo>) -> Result<(), PublishError> {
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
        inner.gap = Some(GapState { live_tracks, live_since: None, held: VecDeque::new(), held_bytes: 0 });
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
        let (frame, _) = self.admit(&mut inner, frame)?;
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
        let on_keyframe = kind == MediaKind::Video && frame.keyframe;
        let cut = on_keyframe || !has_video;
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
        inner.timelines.restart();
        let Some(live) = gap.live_tracks else {
            inner.clear_tracks();
            self.tracks_tx.send_replace(None);
            return;
        };
        let live: Arc<[TrackInfo]> = live.into();
        inner.install_tracks(live.clone(), true);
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
