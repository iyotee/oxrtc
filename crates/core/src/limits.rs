//! Every bound the core enforces, in one place.

use std::time::Duration;

use crate::queue::{ConsumerClass, QueueBudget};

/// Resource limits and timings. The defaults suit a NVR of a few dozen
/// cameras on a Raspberry Pi 5; each one is a ceiling, not a reservation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Streams in a hub.
    pub max_streams: usize,
    /// Streams that a `paths:` pattern may make from clients' requests at
    /// once, counted inside `max_streams` (`api.max_dynamic_streams`).
    pub max_dynamic_streams: usize,
    /// Sources in one stream.
    pub max_sources_per_stream: usize,
    /// Tracks in one source.
    pub max_tracks_per_source: usize,
    /// Consumers of one stream (viewers, relays, preloads).
    pub max_consumers_per_stream: usize,
    /// Largest frame accepted from a source.
    pub max_frame_bytes: usize,
    /// Largest unit accepted on a data track (KLV, other metadata), refused
    /// above with a counter: a data unit is never decoded by the core, only
    /// queued, so it is bounded far below a picture.
    pub max_data_unit: usize,
    /// What a live consumer's queue holds (a WebRTC viewer, a still): beyond
    /// it, frames are dropped and video resumes at a keyframe
    /// ([`crate::queue`]).
    pub live_queue: QueueBudget,
    /// What a recorder's queue holds (an RTSP reader): deep enough to ride
    /// out a reader's pause of several seconds without a hole.
    pub recorder_queue: QueueBudget,
    /// Bytes of the current group of pictures kept so that a new consumer
    /// starts at once on the last keyframe. 0 disables the cache.
    pub gop_cache_bytes: usize,
    /// Frames held for a subscription while its tracks are being resolved.
    pub max_backlog_frames: usize,
    /// How long, from the subscribe call, a subscription waits for its
    /// sources' tracks before it goes on with those it has. Keep it under the
    /// egress's own answer deadline, or that one fires first.
    pub probe_timeout: Duration,
    /// How much longer, in all from the subscribe call, a subscription with
    /// no track yet waits while a source of it is still starting (none has
    /// failed): a transcode of a one-picture-a-second webcam is FFmpeg
    /// probing for 20 s, and go2rtc waits that out. A source that fails is
    /// given up at once, so a camera that is down is not waited for. Keep it
    /// under the egress's own answer deadline (WHEP's, DESCRIBE's: 29 s;
    /// openIVR gives a WHEP offer 30 s).
    pub first_track_timeout: Duration,
    /// A connection that produces no frame within this is restarted.
    pub connect_timeout: Duration,
    /// A running source silent for this long is restarted.
    pub stall_timeout: Duration,
    /// The shortest silence that restarts a source judged by its own cadence
    /// ([`crate::cadence`]): a source that has shown its rhythm is restarted
    /// after [`crate::cadence::SILENCE_FACTOR`] times its longest gap, never
    /// sooner than this, never later than its stall timeout. A source that
    /// reads this server is not judged so: its silence is its input's.
    pub silence_floor: Duration,
    /// A source with no consumer left is stopped after this.
    pub idle_grace: Duration,
    /// The same for a source whose runs transcode
    /// ([`crate::SourceDriver::transcodes`]): an FFmpeg costs a core and
    /// 70 to 110 MiB while it waits for a consumer that may not come.
    pub transcode_idle_grace: Duration,
    /// First reconnection delay.
    pub backoff_initial: Duration,
    /// Longest reconnection delay (jitter included), so also how late a
    /// camera that comes back can be noticed.
    pub backoff_max: Duration,
    /// A connection that delivered media for this long resets the backoff.
    pub healthy_after: Duration,
    /// The delay between attempts at a source that dropped after it delivered,
    /// while each attempt fails at once ([`crate::SourceDriver::cheap_attempts`],
    /// in under [`crate::Limits::cheap_attempt`]) and for at most
    /// `quick_retry_for` after it dropped: a camera back from an outage is
    /// read within this of its return, where the backoff let it wait up to
    /// `backoff_max`. Refused credentials and a declined request keep their
    /// own backoffs.
    pub quick_retry: Duration,
    /// How long after a source dropped the short cadence lasts.
    pub quick_retry_for: Duration,
    /// An attempt that failed in less than this cost nothing but a refusal.
    pub cheap_attempt: Duration,
    /// First delay after refused credentials, and its ceiling: a camera that
    /// counts failed logins locks the account (for every client) when a
    /// changed password is retried every `backoff_max`.
    pub auth_backoff_initial: Duration,
    /// See `auth_backoff_initial`.
    pub auth_backoff_max: Duration,
    /// First delay after a run the peer declined (`SourceError::Declined`)
    /// when the source has delivered nothing since its demand began, and its
    /// ceiling. The sound transcode of a webcam with no microphone is declined
    /// by its input at every run, for as long as a viewer asks for its sound:
    /// at `backoff_max` that was two FFmpeg runs every 5 s per camera, for
    /// the whole viewing. A source that delivered keeps the fast backoff, so a
    /// camera back from an outage is noticed as quickly as before.
    pub declined_backoff_initial: Duration,
    /// See `declined_backoff_initial`.
    pub declined_backoff_max: Duration,
    /// Outbound pushes: how many, and how a failed one is retried
    /// ([`crate::push`]).
    pub push: crate::push::PushLimits,
    /// Two-way audio: lines, queues, durations, caches ([`crate::talk`]).
    pub talk: crate::talk::TalkLimits,
}

impl Limits {
    /// The queue budget of a consumer of `class`.
    pub fn queue_budget(&self, class: ConsumerClass) -> QueueBudget {
        match class {
            ConsumerClass::Live => self.live_queue,
            ConsumerClass::Recorder => self.recorder_queue,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_streams: 512,
            max_dynamic_streams: 256,
            max_sources_per_stream: 8,
            max_tracks_per_source: 8,
            max_consumers_per_stream: 64,
            max_frame_bytes: 8 * 1024 * 1024,
            max_data_unit: 64 * 1024,
            // 2 s: a viewer further behind is better served by the latest
            // keyframe. 8 MiB holds those 2 s of a 4K camera with room.
            live_queue: QueueBudget { max_bytes: 8 * 1024 * 1024, max_age: Duration::from_secs(2) },
            // 10 s: a recorder paused that long (a segmenter rotating its
            // file, a reader descheduled on a loaded Pi) loses nothing. 32 MiB
            // is 10 s at about 26 Mbit/s; the old ring of 256 items was about
            // 4 s of a camera's picture and its Opus sound.
            recorder_queue: QueueBudget { max_bytes: 32 * 1024 * 1024, max_age: Duration::from_secs(10) },
            gop_cache_bytes: 8 * 1024 * 1024,
            max_backlog_frames: 1024,
            // 10 s equalled WHEP's answer deadline, which starts first and so
            // always fired first: a missing sound track failed the whole answer.
            probe_timeout: Duration::from_secs(8),
            // go2rtc answered the owner's 1 picture-a-second webcam (FFmpeg
            // probes 20 pictures of it) after 28.6 s; openIVR waits 30 s.
            first_track_timeout: Duration::from_secs(28),
            connect_timeout: Duration::from_secs(15),
            stall_timeout: Duration::from_secs(15),
            // The owner's reference camera (.149) stops sending for a few
            // seconds now and then and resumes by itself with what it held
            // back: 4.4 s measured on 2026-11-11, and at 5 s go2rtc sometimes
            // lost patience first - it reopened the sessions of a camera that
            // rations them, the camera refused, and one short freeze became
            // ten minutes of warnings (openIVR's patience.py). 5 s was the
            // floor first chosen from 27 five-minute runs that never caught
            // such a pause (1.9 s at most); twice that pause and more (D34).
            silence_floor: Duration::from_secs(10),
            idle_grace: Duration::from_secs(5),
            // 0: an FFmpeg is stopped with its last consumer, as go2rtc's
            // are. Its start is 0.1 to 0.3 s for a webcam or a camera held
            // by the recorder (D36), and a 5 s grace cost the bench's RC3
            // 17.9 % of a core where go2rtc spent 6.3 (4.7 with 0), and RC2
            // 163 MiB against 141 (90 with 0), for 50 to 110 ms of RC2's
            // warm first frame (148-221 ms against 201-262).
            transcode_idle_grace: Duration::ZERO,
            backoff_initial: Duration::from_millis(500),
            // 30 s made a camera back from a 60 s outage wait 18 s for its
            // next attempt (the bench's R01: 13 s mean recovery, go2rtc 5.5 s),
            // and a NVR records nothing meanwhile. Retrying a camera that is
            // down every 5 s costs it one refused connection.
            backoff_max: Duration::from_secs(5),
            healthy_after: Duration::from_secs(10),
            // Two refused connections a second for two minutes - a camera's
            // or a switch's reboot - then the backoff (D34).
            quick_retry: Duration::from_millis(500),
            quick_retry_for: Duration::from_secs(120),
            cheap_attempt: Duration::from_secs(2),
            auth_backoff_initial: Duration::from_secs(30),
            auth_backoff_max: Duration::from_secs(600),
            declined_backoff_initial: Duration::from_secs(5),
            declined_backoff_max: Duration::from_secs(60),
            push: crate::push::PushLimits::default(),
            talk: crate::talk::TalkLimits::default(),
        }
    }
}

/// The names of the limits [`Limits::live_changes`] and
/// [`Limits::with_live_from`] move while the hub runs, each the name of the
/// field. Every other field is read at start (a timing every running source
/// has already taken, a size a channel was built with): a change of one
/// needs a restart.
pub const LIVE_LIMITS: &[&str] = &[
    "max_streams",
    "max_consumers_per_stream",
    "idle_grace",
    "transcode_idle_grace",
    "live_queue",
    "recorder_queue",
    "gop_cache_bytes",
];

impl Limits {
    /// Which of [`LIVE_LIMITS`] differ between `self` and `wanted`.
    pub fn live_changes(&self, wanted: &Limits) -> Vec<&'static str> {
        let moved = [
            self.max_streams != wanted.max_streams,
            self.max_consumers_per_stream != wanted.max_consumers_per_stream,
            self.idle_grace != wanted.idle_grace,
            self.transcode_idle_grace != wanted.transcode_idle_grace,
            self.live_queue != wanted.live_queue,
            self.recorder_queue != wanted.recorder_queue,
            self.gop_cache_bytes != wanted.gop_cache_bytes,
        ];
        LIVE_LIMITS.iter().zip(moved).filter(|(_, moved)| *moved).map(|(name, _)| *name).collect()
    }

    /// `self` with the [`LIVE_LIMITS`] taken from `wanted`.
    pub fn with_live_from(&self, wanted: &Limits) -> Limits {
        Limits {
            max_streams: wanted.max_streams,
            max_consumers_per_stream: wanted.max_consumers_per_stream,
            idle_grace: wanted.idle_grace,
            transcode_idle_grace: wanted.transcode_idle_grace,
            live_queue: wanted.live_queue,
            recorder_queue: wanted.recorder_queue,
            gop_cache_bytes: wanted.gop_cache_bytes,
            ..self.clone()
        }
    }
}

/// The hub's limits as one shared, replaceable value: the hub, every stream
/// and every slot hold the same cell, so [`crate::Hub::set_limits`] reaches
/// them all. A reader takes a snapshot ([`LimitsCell::get`]) and never sees a
/// half-changed set; a change is read by what asks next (a new consumer, an
/// idle check, a new subscription), and nothing already running is cut by it.
#[derive(Debug, Clone)]
pub struct LimitsCell(std::sync::Arc<std::sync::RwLock<std::sync::Arc<Limits>>>);

impl LimitsCell {
    pub(crate) fn new(limits: Limits) -> Self {
        Self(std::sync::Arc::new(std::sync::RwLock::new(std::sync::Arc::new(limits))))
    }

    /// The limits now.
    pub fn get(&self) -> std::sync::Arc<Limits> {
        self.0.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub(crate) fn set(&self, limits: Limits) {
        *self.0.write().unwrap_or_else(std::sync::PoisonError::into_inner) = std::sync::Arc::new(limits);
    }
}
