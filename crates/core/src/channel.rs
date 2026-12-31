//! Per-source fan-out: a queue per consumer, bounded by its class's budget
//! ([`crate::queue`]), plus the cache of the current group of pictures.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use crate::accounts::Holding;
use crate::cadence::Cadence;
use crate::error::PublishError;
use crate::frame::{Frame, validate_avcc};
use crate::keyframe_lateness::KeyframeLateness;
use crate::limits::Limits;
use crate::media::{MediaKind, TrackInfo};
use crate::memory::MemoryBudget;
use crate::picture_rate::PictureRate;
use crate::queue::{ConsumerQueue, QueueBudget};
use crate::timeline::Timelines;

/// What travels through a consumer's queue. A new track list goes through
/// the same queue as the frames, so a consumer sees them in order.
#[derive(Debug, Clone)]
pub(crate) enum Item {
    Tracks(Arc<[TrackInfo]>),
    Frame(Arc<Frame>),
    /// Frames the source never delivered were skipped (a cutover from a slate
    /// without waiting for a keyframe): the consumer resumes at the next one.
    Discontinuity,
}

/// Counters of one source.
#[derive(Debug, Default)]
pub(crate) struct Counters {
    pub(crate) frames: AtomicU64,
    pub(crate) bytes: AtomicU64,
    pub(crate) rejected: AtomicU64,
    /// Data units refused for their size ([`crate::Limits::max_data_unit`]);
    /// also counted in `rejected`.
    pub(crate) data_refused: AtomicU64,
    /// What the slate published (never in `frames`/`bytes`: those are the
    /// source's): its frames, their bytes, the runs of the slate.
    pub(crate) gap_frames: AtomicU64,
    pub(crate) gap_bytes: AtomicU64,
    pub(crate) gap_runs: AtomicU64,
}

#[derive(Debug, Default)]
struct Inner {
    tracks: Option<Arc<[TrackInfo]>>,
    gop_track: Option<u8>,
    gop: Vec<Arc<Frame>>,
    gop_bytes: usize,
    gop_open: bool,
    /// The operator's maintenance slate is set and has not begun: what the
    /// source sends is for no reader ([`Channel::withhold`]).
    withheld: bool,
    /// Bytes of the current group of pictures of the video track, and of
    /// the last whole one: a pooled reader's floor ([`crate::memory`]).
    group_bytes: usize,
    last_group_bytes: usize,
    last_frame: Option<Instant>,
    track_frames: Vec<u64>,
    /// Outlives the source's connections ([`crate::timeline`]).
    timelines: Timelines,
    /// The gaps between the source's frames, across its connections
    /// ([`crate::cadence`]).
    cadence: Cadence,
    /// The pace of its video track's pictures, across its connections.
    picture_rate: PictureRate,
    /// How late its video track's keyframes come, on this connection (W8).
    lateness: Option<KeyframeLateness>,
    /// The consumers' queues; a consumer gone leaves a dead entry, pruned
    /// at the next item.
    consumers: Vec<Weak<ConsumerQueue>>,
    /// The slate, while one runs ([`crate::gap`]); it outlives
    /// [`Channel::reset`].
    gap: Option<gap::GapState>,
}

impl Inner {
    fn has_consumers(&self) -> bool {
        self.consumers.iter().any(|queue| queue.strong_count() > 0)
    }

    /// Makes `tracks` the list consumers are told: the cached group and the
    /// counts start again, the timelines continue, and consumers are told in
    /// order with the frames. `live` for the source's list (its keyframe
    /// lateness is watched), not for a slate's.
    fn install_tracks(&mut self, tracks: Arc<[TrackInfo]>, live: bool) {
        let gop_track = tracks.iter().position(|t| t.kind == MediaKind::Video).and_then(|p| u8::try_from(p).ok());
        self.tracks = Some(tracks.clone());
        self.track_frames = vec![0; tracks.len()];
        self.timelines.set_tracks(&tracks);
        self.gop_track = gop_track;
        self.gop.clear();
        self.gop_bytes = 0;
        self.gop_open = false;
        // Another track list starts its groups again.
        self.group_bytes = 0;
        self.last_group_bytes = 0;
        self.lateness = gop_track
            .filter(|_| live)
            .and_then(|p| tracks.get(usize::from(p)))
            .map(|video| KeyframeLateness::new(video.clock_rate));
        self.deliver(&Item::Tracks(tracks));
    }

    /// Hands `item` to every consumer, each within its own budget.
    fn deliver(&mut self, item: &Item) {
        let _profiled = crate::prof_span!("hub_fan_out");
        let (now, video) = (Instant::now(), self.gop_track);
        // A stream with no picture has no group: no floor (its count would
        // never be reset by a keyframe).
        let floor = if video.is_some() { self.last_group_bytes.max(self.group_bytes) } else { 0 };
        self.consumers.retain(|queue| match queue.upgrade() {
            Some(queue) => {
                queue.push_within(item.clone(), video, floor, now);
                true
            }
            None => false,
        });
    }
}

/// A source's channel. One producer, any number of consumers.
#[derive(Debug)]
pub(crate) struct Channel {
    inner: Mutex<Inner>,
    tracks_tx: watch::Sender<Option<Arc<[TrackInfo]>>>,
    pub(crate) counters: Counters,
    max_frame_bytes: usize,
    max_data_unit: usize,
    max_tracks: usize,
    /// `api.gop_cache_mib` in bytes, changeable while the source runs ([`Channel::set_gop_cache_bytes`]).
    gop_cache_bytes: AtomicUsize,
    /// The hub's epoch, which every track's timeline counts from.
    epoch: Instant,
    /// The source, redacted, as the log names it.
    label: String,
    /// Whether a group of pictures larger than the cache was logged: once
    /// per source, reconnections included.
    gop_overflow_logged: AtomicBool,
    /// The last track list the source itself announced in this process, kept
    /// across reconnections and never set from a slate: the shape a slate
    /// takes when nothing else says ([`Channel::last_shape`]).
    last_shape: Mutex<Option<Vec<TrackInfo>>>,
    /// Consumers asking the source for a keyframe ([`crate::keyframe_request`]).
    pub(crate) keyframe_signal: crate::keyframe_request::KeyframeSignal,
}

/// What a new consumer starts from: the current tracks, the cached group of
/// pictures, and its queue, which receives what follows them.
pub(crate) type Attachment = (Option<Arc<[TrackInfo]>>, Vec<Arc<Frame>>, Arc<ConsumerQueue>);

impl Drop for Channel {
    fn drop(&mut self) {
        let inner = self.inner.get_mut().unwrap_or_else(PoisonError::into_inner);
        for queue in inner.consumers.iter().filter_map(Weak::upgrade) {
            queue.close();
        }
    }
}

impl Channel {
    /// The channel of the source `label` (redacted: it is logged).
    pub(crate) fn new(limits: &Limits, epoch: Instant, label: String) -> Arc<Self> {
        let (tracks_tx, _) = watch::channel(None);
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            tracks_tx,
            counters: Counters::default(),
            max_frame_bytes: limits.max_frame_bytes,
            max_data_unit: limits.max_data_unit,
            max_tracks: limits.max_tracks_per_source,
            gop_cache_bytes: AtomicUsize::new(limits.gop_cache_bytes),
            epoch,
            label,
            gop_overflow_logged: AtomicBool::new(false),
            last_shape: Mutex::new(None),
            keyframe_signal: crate::keyframe_request::KeyframeSignal::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Forgets the connection's tracks and cache, before a reconnection. The
    /// timelines stay while a consumer is attached, which reads across the
    /// restart: the next run continues after what it was given. With none,
    /// nobody saw that history, and the next run starts on the wall clock.
    pub(crate) fn reset(&self) {
        {
            let mut inner = self.lock();
            if inner.gap.is_some() {
                // A new attempt of a source whose slate runs: the slate, its
                // tracks, its cached group and its timelines stay; what the
                // last connection held for a cutover goes.
                inner.reset_beside_gap();
                return;
            }
            let mut timelines = std::mem::take(&mut inner.timelines);
            if inner.has_consumers() {
                timelines.restart();
            } else {
                timelines = timelines.forgotten();
            }
            let consumers = std::mem::take(&mut inner.consumers);
            let mut cadence = std::mem::take(&mut inner.cadence);
            cadence.restart();
            let mut picture_rate = std::mem::take(&mut inner.picture_rate);
            picture_rate.restart();
            *inner = Inner { timelines, consumers, cadence, picture_rate, ..Inner::default() };
        }
        self.tracks_tx.send_replace(None);
    }

    /// The latest time given on each track so far.
    pub(crate) fn timeline_highs(&self) -> crate::timeline::Highs {
        self.lock().timelines.highs()
    }

    /// This channel's source takes the place of one that had reached `highs`
    /// ([`Timelines::inherit`]).
    pub(crate) fn inherit_timeline(&self, highs: &[(MediaKind, u32, i64)]) {
        self.lock().timelines.inherit(highs);
    }

    pub(crate) fn set_tracks(&self, tracks: Vec<TrackInfo>) -> Result<(), PublishError> {
        if tracks.is_empty() {
            return Err(PublishError::InvalidTracks("no track"));
        }
        if tracks.len() > self.max_tracks {
            return Err(PublishError::InvalidTracks("too many tracks"));
        }
        *self.last_shape.lock().unwrap_or_else(PoisonError::into_inner) = Some(tracks.clone());
        let tracks: Arc<[TrackInfo]> = tracks.into();
        {
            let mut inner = self.lock();
            if inner.gap.is_some() {
                // The slate stays until this source's first keyframe.
                inner.hold_tracks(tracks.to_vec());
                return Ok(());
            }
            inner.install_tracks(tracks.clone(), true);
        }
        self.tracks_tx.send_replace(Some(tracks));
        Ok(())
    }

    pub(crate) fn publish(&self, frame: Frame) -> Result<(), PublishError> {
        let _profiled = crate::prof_span!("hub_publish");
        let result = self.try_publish(frame);
        if result.is_err() {
            self.counters.rejected.fetch_add(1, Ordering::Relaxed);
        }
        result
    }

    /// A frame the source could not build counts as refused: see
    /// [`ProducerSink::reject`].
    pub(crate) fn reject(&self) {
        self.counters.rejected.fetch_add(1, Ordering::Relaxed);
    }

    fn try_publish(&self, frame: Frame) -> Result<(), PublishError> {
        self.check_size(&frame)?;
        let mut inner = self.lock();
        if inner.gap.is_some() {
            return self.publish_beside_gap(&mut inner, frame);
        }
        if inner.withheld {
            // Alive for the watchdog and the cadence, seen by nobody.
            let now = Instant::now();
            inner.last_frame = Some(now);
            inner.cadence.frame(now);
            return Ok(());
        }
        self.publish_live(&mut inner, frame)
    }

    fn check_size(&self, frame: &Frame) -> Result<(), PublishError> {
        let size = frame.data.len();
        if size == 0 {
            return Err(PublishError::Malformed(crate::error::FrameError::Empty));
        }
        if size > self.max_frame_bytes {
            return Err(PublishError::TooLarge { size, limit: self.max_frame_bytes });
        }
        Ok(())
    }

    /// The source's own frame: validated, dated, cached, counted (it is the
    /// source's, the watchdog sees it) and delivered.
    fn publish_live(&self, inner: &mut Inner, frame: Frame) -> Result<(), PublishError> {
        let size = frame.data.len();
        let (frame, clock_rate) = self.admit(inner, frame)?;
        let now = Instant::now();
        inner.last_frame = Some(now);
        inner.cadence.frame(now);
        if inner.gop_track == Some(frame.track) {
            // Decode times: they step evenly where B-frames make `pts` jump.
            let at = frame.decode_time();
            inner.picture_rate.picture(at, clock_rate);
            if let Some(lateness) = &mut inner.lateness {
                lateness.saw(at, frame.received, frame.keyframe);
            }
        }
        if let Some(count) = inner.track_frames.get_mut(usize::from(frame.track)) {
            *count += 1;
        }
        self.counters.frames.fetch_add(1, Ordering::Relaxed);
        self.counters.bytes.fetch_add(size as u64, Ordering::Relaxed);
        inner.deliver(&Item::Frame(frame));
        Ok(())
    }

    /// What a frame of the source and a frame of the slate share: it names a
    /// track of the list, its length prefixes add up, it is dated on the
    /// timeline, and it joins the cached group of pictures.
    fn admit(&self, inner: &mut Inner, mut frame: Frame) -> Result<(Arc<Frame>, u32), PublishError> {
        let size = frame.data.len();
        let track = inner
            .tracks
            .as_ref()
            .ok_or(PublishError::NoTracks)?
            .get(usize::from(frame.track))
            .ok_or(PublishError::UnknownTrack(frame.track))?;
        let (codec, clock_rate) = (track.codec, track.clock_rate);
        if codec.is_nal_based() {
            validate_avcc(&frame.data)?;
        }
        let data = track.kind == MediaKind::Data;
        if data {
            // A data unit stands alone, is never decoded here and is bounded
            // by its own, smaller limit (F30 CDC4, D234).
            if size > self.max_data_unit {
                self.counters.data_refused.fetch_add(1, Ordering::Relaxed);
                return Err(PublishError::TooLarge { size, limit: self.max_data_unit });
            }
            frame.keyframe = true;
        }
        inner.timelines.place(&mut frame, self.epoch);
        let frame = Arc::new(frame);
        if data {
            // No group of pictures for a data track: every unit is
            // independent, and a consumer that attaches later is not handed
            // the units of the video's last group (they would be stale).
            return Ok((frame, clock_rate));
        }
        if inner.gop_track == Some(frame.track) && frame.keyframe {
            inner.last_group_bytes = inner.group_bytes;
            inner.group_bytes = 0;
        }
        inner.group_bytes = inner.group_bytes.saturating_add(size);
        let gop_limit = self.gop_cache_bytes.load(Ordering::Relaxed);
        if gop_limit > 0 {
            if inner.gop_track == Some(frame.track) && frame.keyframe {
                inner.gop.clear();
                inner.gop_bytes = 0;
                inner.gop_open = true;
            }
            if inner.gop_open {
                if inner.gop_bytes + size > gop_limit {
                    // The group as it outgrew the cache: this frame included,
                    // in its count as in its bytes.
                    let (frames, bytes) = (inner.gop.len() + 1, inner.gop_bytes + size);
                    inner.gop.clear();
                    inner.gop_bytes = 0;
                    inner.gop_open = false;
                    self.gop_overflowed(frames, bytes);
                } else {
                    inner.gop_bytes += size;
                    inner.gop.push(frame.clone());
                }
            }
        }
        Ok((frame, clock_rate))
    }

    /// Says, once per source, that its group of pictures outgrew the cache:
    /// until its next keyframe, a new consumer starts at that keyframe and a
    /// viewer's keyframe request goes unanswered, which nothing else shows.
    fn gop_overflowed(&self, frames: usize, bytes: usize) {
        if !self.gop_overflow_logged.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                source = %self.label,
                frames,
                bytes,
                limit = self.gop_cache_bytes.load(Ordering::Relaxed),
                "group of pictures larger than the keyframe cache (api.gop_cache_mib): new consumers wait for the \
                 next keyframe; said once per source"
            );
        }
    }

    /// Changes the keyframe cache's size while the source runs
    /// (`api.gop_cache_mib` applied live). A group already cached that no
    /// longer fits (or a cache turned off) is dropped at once, so that no new
    /// consumer starts from a cache the setting forbids; a group that still
    /// fits stays, and the next keyframe starts the next one under the new
    /// size. Nobody who is already attached notices.
    pub(crate) fn set_gop_cache_bytes(&self, bytes: usize) {
        let mut inner = self.lock();
        self.gop_cache_bytes.store(bytes, Ordering::Relaxed);
        if bytes == 0 || inner.gop_bytes > bytes {
            inner.gop.clear();
            inner.gop_bytes = 0;
            inner.gop_open = false;
        }
    }

    /// The keyframe cache's size now, in bytes.
    #[cfg(test)]
    pub(crate) fn gop_cache_limit(&self) -> usize {
        self.gop_cache_bytes.load(Ordering::Relaxed)
    }

    /// A new consumer with a queue of `budget` (drawing from `pool` too,
    /// when given), and what it starts from.
    pub(crate) fn attach(&self, budget: QueueBudget, pool: Option<Arc<MemoryBudget>>) -> Attachment {
        let queue = match pool {
            Some(pool) => ConsumerQueue::pooled(budget, pool),
            None => Arc::new(ConsumerQueue::new(budget)),
        };
        let mut inner = self.lock();
        let gop = if inner.gop_open { inner.gop.clone() } else { Vec::new() };
        inner.consumers.push(Arc::downgrade(&queue));
        (inner.tracks.clone(), gop, queue)
    }

    /// What this channel holds: its cached group of pictures, the frames
    /// waiting in its consumers' queues, and how many queues that is.
    pub(crate) fn memory(&self) -> (Holding, Holding, u64) {
        let inner = self.lock();
        let gop = if inner.gop_open { Holding::of(inner.gop_bytes, inner.gop.len()) } else { Holding::default() };
        let mut queues = Holding::default();
        let mut readers = 0u64;
        for queue in inner.consumers.iter().filter_map(Weak::upgrade) {
            let (items, bytes) = queue.held();
            queues.add(Holding::of(bytes, items));
            readers += 1;
        }
        (gop, queues, readers)
    }

    /// The cached group of pictures as it is now: from the last keyframe of
    /// the video track to the latest frame, every track's frames in order.
    /// Empty when no keyframe has come yet, or the group outgrew the cache.
    pub(crate) fn gop(&self) -> Vec<Arc<Frame>> {
        let inner = self.lock();
        if inner.gop_open { inner.gop.clone() } else { Vec::new() }
    }

    pub(crate) fn tracks(&self) -> Option<Arc<[TrackInfo]>> {
        self.lock().tracks.clone()
    }

    /// Frames published per track on the current connection.
    pub(crate) fn track_frames(&self) -> Vec<u64> {
        self.lock().track_frames.clone()
    }

    /// The last track list the source announced, if it ever did.
    pub(crate) fn last_shape(&self) -> Option<Vec<TrackInfo>> {
        self.last_shape.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(crate) fn last_frame(&self) -> Option<Instant> {
        self.lock().last_frame
    }

    /// How long the source may stay silent, from its own cadence
    /// ([`Cadence::silence_after`]), and the longest gap that says so.
    pub(crate) fn silence_after(&self, floor: Duration, ceiling: Duration) -> (Duration, Option<Duration>) {
        let inner = self.lock();
        (inner.cadence.silence_after(floor, ceiling), inner.cadence.longest_gap())
    }

    /// The time between two pictures of its video track, once known
    /// ([`PictureRate::interval`]).
    pub(crate) fn picture_interval(&self) -> Option<Duration> {
        self.lock().picture_rate.interval()
    }

    /// The time between two pictures at the rate its video track's source
    /// sends them, once known ([`PictureRate::rate_interval`]).
    pub(crate) fn picture_rate_interval(&self) -> Option<Duration> {
        self.lock().picture_rate.rate_interval()
    }

    /// Whether a connection of its video track's source has shown pictures
    /// long enough for their rate to be the camera's
    /// ([`PictureRate::settled`]).
    pub(crate) fn picture_rate_settled(&self) -> bool {
        self.lock().picture_rate.settled()
    }

    /// The grid its video track's pictures are dated on, when they are
    /// ([`PictureRate::grid`]).
    pub(crate) fn picture_grid(&self) -> Option<Duration> {
        self.lock().picture_rate.grid()
    }

    /// How late the latest keyframes of its video track came
    /// ([`KeyframeLateness::worst`]); zero with no video.
    pub(crate) fn keyframe_lateness(&self) -> Duration {
        self.lock().lateness.as_ref().map_or(Duration::ZERO, |lateness| lateness.worst(Instant::now()))
    }

    pub(crate) fn watch_tracks(&self) -> watch::Receiver<Option<Arc<[TrackInfo]>>> {
        self.tracks_tx.subscribe()
    }
}

/// Where a [`crate::SourceDriver`] publishes: first a track list, then frames
/// that name tracks of that list. A new track list (after a renegotiation)
/// may be published at any time; consumers are told.
#[derive(Debug, Clone)]
pub struct ProducerSink {
    channel: Arc<Channel>,
}

impl ProducerSink {
    pub(crate) fn new(channel: Arc<Channel>) -> Self {
        Self { channel }
    }

    /// Announces the source's tracks. Clears the keyframe cache.
    pub fn set_tracks(&self, tracks: Vec<TrackInfo>) -> Result<(), PublishError> {
        self.channel.set_tracks(tracks)
    }

    /// Publishes a frame, its `pts` in the source's own clock: consumers see
    /// it on the hub's timeline ([`crate::timeline`]). Refused if it names an
    /// unknown track, exceeds the size limit, or (H.264/H.265) its length
    /// prefixes do not add up.
    pub fn publish(&self, frame: Frame) -> Result<(), PublishError> {
        self.channel.publish(frame)
    }

    /// Counts a frame that never reached [`publish`](Self::publish) because
    /// the source could not build it (an access unit cut at
    /// [`max_frame_bytes`](Self::max_frame_bytes), a packet that did not
    /// depacketize): the source's `rejected`, as for a frame `publish` refuses.
    pub fn reject(&self) {
        self.channel.reject();
    }

    /// The largest frame, in bytes, [`publish`](Self::publish) takes
    /// ([`crate::Limits::max_frame_bytes`]): a source that builds its frames
    /// from pieces cuts them there, before they are whole.
    pub fn max_frame_bytes(&self) -> usize {
        self.channel.max_frame_bytes
    }

    /// The consumers' requests for a keyframe, for a source whose peer can
    /// be asked for one ([`crate::keyframe_request`]).
    pub fn keyframe_requests(&self) -> crate::keyframe_request::KeyframeRequests {
        self.channel.keyframe_signal.handle()
    }

    /// The tracks announced so far on this connection.
    pub fn tracks(&self) -> Option<Arc<[TrackInfo]>> {
        self.channel.tracks()
    }
}

#[path = "channel_gap.rs"]
mod gap;

#[cfg(test)]
#[path = "channel_tests.rs"]
mod tests;
