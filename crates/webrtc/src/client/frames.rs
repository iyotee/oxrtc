//! From what str0m reassembled to what the stream publishes: the tracks, the
//! dates and the keyframe rule of one pulled session.
//!
//! str0m hands over whole access units (Annex B for H.264 and H.265, the
//! payload for Opus and G.711), so nothing is depacketized here; the units
//! become the core's length-prefixed form and are dated on one timeline.
//!
//! - **The tracks come from the media** (D111): a pulled source's codecs are
//!   known after the negotiation but its H.264 and H.265 parameter sets only
//!   from its first keyframe, so the list is announced when every negotiated
//!   line has delivered (video: a keyframe that carries its sets) or
//!   `tracks_gather` has passed since the first line did (MediaMTX's
//!   `whepTrackGatherTimeout`, 2 s); a line that comes later is added to the
//!   list. A picture that is arriving is waited for longer ([`PICTURE_WAIT`]):
//!   a reader never takes a kind its first list lacked. What arrives for a
//!   line before the list is announced waits, in bounds
//!   ([`MAX_WAITING_FRAMES`], [`MAX_WAITING_BYTES`]).
//! - **Video starts at a keyframe**, and after any break in the sequence
//!   numbers waits for the next: a consumer is never given a picture that
//!   cannot be decoded. [`Pushed::keyframe_wanted`] says when to ask for one.
//! - **One timeline**: each line's RTP time counts from its first packet,
//!   placed by the wall clock at which that packet arrived, so sound and
//!   picture keep the gap between them until the sender reports align them
//!   (WP2).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bytes::Bytes;
use oxrtc_core::frame::annex_b_to_avcc;
use oxrtc_core::{Codec, CodecParams, Frame, MediaKind, ProducerSink, TrackInfo};
use str0m::format::Codec as RtcCodec;
use str0m::media::Mid;

use super::codecs::track_codec;
use super::params::parameter_sets;
use super::timing::{Reference, Report, Timing};

/// Media lines a session follows; a peer that negotiates more is refused at
/// the SDP (see `offer.rs`), this is the bound of the table itself.
pub(crate) const MAX_LINES: usize = 8;
/// How long the list waits for a picture that is arriving but has not shown
/// its parameter sets (its first keyframe may be a whole group of pictures
/// away, and a camera server cannot always be asked for one). A reader never
/// takes a kind its first list lacked, so a list of the sound alone would cost
/// every early viewer the picture. Within the 29 s a WHEP offer waits.
pub(crate) const PICTURE_WAIT: Duration = Duration::from_secs(8);
/// Frames kept while the track list waits for the other lines.
pub(crate) const MAX_WAITING_FRAMES: usize = 256;
/// Bytes kept while the track list waits.
pub(crate) const MAX_WAITING_BYTES: usize = 8 << 20;

/// What str0m delivered, without str0m's types, so that this module is tested
/// without a connection.
pub(crate) struct Incoming<'a> {
    pub(crate) mid: Mid,
    pub(crate) codec: RtcCodec,
    pub(crate) clock_rate: u32,
    pub(crate) channels: u16,
    /// The RTP time of the unit, extended.
    pub(crate) time: u64,
    /// When its first packet arrived.
    pub(crate) at: Instant,
    /// Whether the unit follows the previous one without a gap.
    pub(crate) contiguous: bool,
    pub(crate) keyframe: bool,
    /// The sender's latest report for the line, if it has sent one.
    pub(crate) sender: Option<Report>,
    pub(crate) data: &'a [u8],
}

/// What [`Publisher::push`] did, for the caller's own bookkeeping.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pushed {
    /// The picture cannot go on without a keyframe: ask the peer for one.
    pub(crate) keyframe_wanted: bool,
}

/// Counters of what was published.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Published {
    pub(crate) frames: u64,
    pub(crate) bytes: u64,
    /// Units dropped: not a track, before a keyframe, after a break, past a bound.
    pub(crate) dropped: u64,
    /// Units the sink refused.
    pub(crate) refused: u64,
    /// Sender reports that moved a line's dates, and those not believed.
    pub(crate) aligned: u64,
    pub(crate) unbelieved: u64,
    /// Units over the stream's frame bound, dropped (a picture among them asks for a keyframe).
    pub(crate) oversize: u64,
    /// Empty units (Chrome sends some: padding, a silent frame without a payload), dropped
    /// and not counted among the units lost: their sequence numbers were received.
    pub(crate) empty: u64,
    /// The track list announced again because a keyframe carried other parameter sets.
    pub(crate) reannounced: u64,
    /// Pictures and keyframes published, for the frame rate and the keyframe count.
    pub(crate) pictures: u64,
    pub(crate) keyframes: u64,
}

struct Line {
    mid: Mid,
    codec: Codec,
    kind: MediaKind,
    clock_rate: u32,
    channels: u16,
    params: Option<CodecParams>,
    /// Where its units sit on the timeline ([`super::timing`]).
    timing: Timing,
    /// The last sender report taken, so that a repeated one is not taken again.
    last_report: Option<Report>,
    need_keyframe: bool,
    /// Its index in the announced list.
    index: Option<u8>,
}

/// What a line made of a unit.
struct Gate {
    /// The unit is not published (a picture that cannot be started from).
    skip: bool,
    keyframe_wanted: bool,
    /// The keyframe carries parameter sets other than the track's (a camera
    /// switched, a screen share resized): the track list is announced again.
    params_changed: bool,
}

impl Line {
    /// The keyframe rule of a video line; sound always passes.
    fn gate(&mut self, unit: &Incoming<'_>) -> Gate {
        let mut gate = Gate { skip: false, keyframe_wanted: false, params_changed: false };
        if self.kind != MediaKind::Video {
            return gate;
        }
        if !unit.contiguous && !self.need_keyframe {
            self.need_keyframe = true;
            gate.keyframe_wanted = true;
        }
        if self.need_keyframe && !unit.keyframe {
            return Gate { skip: true, keyframe_wanted: true, ..gate };
        }
        if unit.keyframe {
            let sets = parameter_sets(self.codec, unit.data);
            match (&self.params, sets) {
                (None, sets) => self.params = sets,
                // A keyframe that carries sets other than the track's: the
                // picture changed shape, the readers are told.
                (Some(known), Some(sets)) if *known != sets => {
                    self.params = Some(sets);
                    gate.params_changed = true;
                }
                _ => {}
            }
            if self.params.is_none() {
                // A keyframe with no sets cannot start a track.
                return Gate { skip: true, keyframe_wanted: true, ..gate };
            }
            self.need_keyframe = false;
        }
        gate
    }
}

struct Waiting {
    mid: Mid,
    pts: i64,
    keyframe: bool,
    data: Bytes,
}

/// The publishing end of one pulled session.
pub(crate) struct Publisher {
    sink: ProducerSink,
    lines: Vec<Line>,
    announced: Vec<Mid>,
    /// Lines the negotiation made that carry media this session follows.
    expected: usize,
    gather: Duration,
    first_ready: Option<Instant>,
    t0: Option<Instant>,
    reference: Reference,
    waiting: VecDeque<Waiting>,
    waiting_bytes: usize,
    stats: Published,
    /// The track list as last announced, for the listings.
    listed: Vec<TrackInfo>,
}

impl Publisher {
    pub(crate) fn new(sink: ProducerSink, gather: Duration) -> Self {
        Self {
            sink,
            lines: Vec::new(),
            announced: Vec::new(),
            expected: 0,
            gather,
            first_ready: None,
            t0: None,
            reference: Reference::default(),
            waiting: VecDeque::new(),
            waiting_bytes: 0,
            stats: Published::default(),
            listed: Vec::new(),
        }
    }

    /// The negotiation made `n` media lines this session follows.
    pub(crate) fn expect(&mut self, n: usize) {
        self.expected = n.min(MAX_LINES);
    }

    pub(crate) fn stats(&self) -> Published {
        self.stats
    }

    /// The tracks announced to the stream's readers, empty before the first list.
    pub(crate) fn listed(&self) -> &[TrackInfo] {
        &self.listed
    }

    /// When the track list must be announced with what has come, if lines are
    /// still missing.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        match (&self.first_ready, self.announced.is_empty()) {
            (Some(first), true) => Some(*first + self.gather_time()),
            _ => None,
        }
    }

    /// `tracks_gather`, or longer while a picture that is arriving has yet to
    /// show its sets ([`PICTURE_WAIT`]).
    fn gather_time(&self) -> Duration {
        let arriving = self.lines.iter().any(|l| l.kind == MediaKind::Video && l.params.is_none());
        if arriving { self.gather.max(PICTURE_WAIT) } else { self.gather }
    }

    /// Whether the video line `mid` has yet to deliver a keyframe it can
    /// start from (it has delivered nothing at all, or is waiting after a
    /// break).
    pub(crate) fn video_waiting(&self, mid: Mid) -> bool {
        self.lines.iter().find(|l| l.mid == mid).is_none_or(|l| l.need_keyframe)
    }

    /// A unit of the video line `mid` was dropped before it reached
    /// [`Self::push`] (over the publisher's rate): the sequence numbers show no
    /// gap, so the line must be told, or the next picture would be published
    /// without its reference. It waits for its next keyframe.
    pub(crate) fn lost(&mut self, mid: Mid) {
        if let Some(line) = self.lines.iter_mut().find(|l| l.mid == mid && l.kind == MediaKind::Video) {
            line.need_keyframe = true;
        }
    }

    /// Announces the track list if its time has come (a line is late).
    pub(crate) fn tick(&mut self, now: Instant) {
        if self.deadline().is_some_and(|at| now >= at) {
            self.announce();
        }
    }

    /// Takes one unit from the peer.
    pub(crate) fn push(&mut self, unit: &Incoming<'_>, now: Instant) -> Pushed {
        if unit.data.is_empty() {
            self.stats.empty += 1;
            return Pushed::default();
        }
        let Some((codec, kind)) = track_codec(unit.codec) else {
            self.stats.dropped += 1;
            return Pushed::default();
        };
        if self.line(unit, codec, kind).is_none() {
            self.stats.dropped += 1;
            return Pushed::default();
        }
        self.align(unit);
        if unit.data.len() > self.sink.max_frame_bytes() {
            return self.oversize(unit, codec, kind);
        }
        let Some(line) = self.line(unit, codec, kind) else { return Pushed::default() };
        let gate = line.gate(unit);
        let (mid, index, ready, pts) = (line.mid, line.index, line.params.is_some(), line.timing.date(unit.time));
        let pushed = Pushed { keyframe_wanted: gate.keyframe_wanted };
        if gate.skip {
            self.stats.dropped += 1;
            return pushed;
        }
        let data = if kind == MediaKind::Video {
            match annex_b_to_avcc(unit.data) {
                Ok(data) => data,
                Err(_) => {
                    self.stats.refused += 1;
                    return pushed;
                }
            }
        } else {
            Bytes::copy_from_slice(unit.data)
        };
        let waiting = Waiting { mid, pts, keyframe: unit.keyframe || kind == MediaKind::Audio, data };
        if ready && self.first_ready.is_none() {
            self.first_ready = Some(now);
        }
        if gate.params_changed && index.is_some() {
            self.stats.reannounced += 1;
            self.announce();
        }
        if index.is_some() && self.waiting.is_empty() {
            self.send(waiting);
        } else if ready {
            self.hold(waiting);
            self.maybe_announce(now);
        } else {
            self.stats.dropped += 1;
        }
        pushed
    }

    /// A unit past the stream's frame bound: dropped and counted, and a
    /// picture that is lost makes its line wait for the next keyframe.
    fn oversize(&mut self, unit: &Incoming<'_>, codec: Codec, kind: MediaKind) -> Pushed {
        self.stats.dropped += 1;
        self.stats.oversize += 1;
        let line = self.line(unit, codec, kind);
        match line {
            Some(line) if kind == MediaKind::Video => {
                line.need_keyframe = true;
                Pushed { keyframe_wanted: true }
            }
            _ => Pushed::default(),
        }
    }

    /// Takes the sender report that came with `unit`, once.
    fn align(&mut self, unit: &Incoming<'_>) {
        let Some(report) = unit.sender else { return };
        let Some(line) = self.lines.iter_mut().find(|l| l.mid == unit.mid) else { return };
        if line.last_report == Some(report) {
            return;
        }
        line.last_report = Some(report);
        if self.reference.align(&mut line.timing, report, unit.time) {
            self.stats.aligned += 1;
        } else {
            self.stats.unbelieved += 1;
        }
    }

    /// The line of `unit`, made when it is the first of its mid.
    fn line(&mut self, unit: &Incoming<'_>, codec: Codec, kind: MediaKind) -> Option<&mut Line> {
        if let Some(at) = self.lines.iter().position(|l| l.mid == unit.mid) {
            return self.lines.get_mut(at).filter(|l| l.codec == codec);
        }
        if self.lines.len() >= MAX_LINES {
            return None;
        }
        let t0 = *self.t0.get_or_insert(unit.at);
        let ticks = unit.at.saturating_duration_since(t0).as_micros() * u128::from(unit.clock_rate) / 1_000_000;
        self.lines.push(Line {
            mid: unit.mid,
            codec,
            kind,
            clock_rate: unit.clock_rate,
            channels: unit.channels,
            params: (kind == MediaKind::Audio).then_some(CodecParams::None),
            timing: Timing::new(unit.clock_rate, unit.time, i64::try_from(ticks).unwrap_or(0)),
            last_report: None,
            need_keyframe: kind == MediaKind::Video,
            index: None,
        });
        self.lines.last_mut()
    }

    fn hold(&mut self, unit: Waiting) {
        // Full: the oldest sound makes room (a keyframe that ends a long wait
        // must not be the unit refused).
        while (self.waiting.len() >= MAX_WAITING_FRAMES || self.waiting_bytes + unit.data.len() > MAX_WAITING_BYTES)
            && let Some(at) = self
                .waiting
                .iter()
                .position(|w| self.lines.iter().any(|l| l.mid == w.mid && l.kind == MediaKind::Audio))
            && let Some(old) = self.waiting.remove(at)
        {
            self.waiting_bytes = self.waiting_bytes.saturating_sub(old.data.len());
            self.stats.dropped += 1;
        }
        if self.waiting.len() >= MAX_WAITING_FRAMES || self.waiting_bytes + unit.data.len() > MAX_WAITING_BYTES {
            self.stats.dropped += 1;
            return;
        }
        self.waiting_bytes += unit.data.len();
        self.waiting.push_back(unit);
    }

    fn maybe_announce(&mut self, now: Instant) {
        let ready = self.lines.iter().filter(|l| l.params.is_some()).count();
        let all = self.expected > 0 && ready >= self.expected;
        let late = self.first_ready.is_some_and(|first| now >= first + self.gather_time());
        if self.announced.is_empty() && (all || late) || !self.announced.is_empty() && self.new_line_ready() {
            self.announce();
        }
    }

    fn new_line_ready(&self) -> bool {
        self.lines.iter().any(|l| l.params.is_some() && l.index.is_none())
    }

    /// Announces every line that is ready, in the order they became so (a
    /// line already announced keeps its index), then sends what waited.
    fn announce(&mut self) {
        for line in self.lines.iter().filter(|l| l.params.is_some()) {
            if !self.announced.contains(&line.mid) {
                self.announced.push(line.mid);
            }
        }
        let mut list = Vec::new();
        for (index, mid) in self.announced.iter().enumerate() {
            let Some(line) = self.lines.iter_mut().find(|l| l.mid == *mid) else { continue };
            let Some(params) = line.params.clone() else { continue };
            line.index = u8::try_from(index).ok();
            let mut info = if line.kind == MediaKind::Video {
                TrackInfo::video(line.codec)
            } else {
                TrackInfo::audio(line.codec, line.clock_rate, line.channels)
            };
            info.clock_rate = line.clock_rate;
            list.push(info.with_params(params));
        }
        if list.is_empty() || self.sink.set_tracks(list.clone()).is_err() {
            self.stats.refused += 1;
            return;
        }
        self.listed = list;
        while let Some(unit) = self.waiting.pop_front() {
            self.waiting_bytes = self.waiting_bytes.saturating_sub(unit.data.len());
            self.send(unit);
        }
    }

    fn send(&mut self, unit: Waiting) {
        let Some(index) = self.lines.iter().find(|l| l.mid == unit.mid).and_then(|l| l.index) else {
            self.stats.dropped += 1;
            return;
        };
        let size = unit.data.len() as u64;
        let video = self.lines.iter().any(|l| l.mid == unit.mid && l.kind == MediaKind::Video);
        let keyframe = unit.keyframe && video;
        match self.sink.publish(Frame::new(index, unit.pts, unit.keyframe, unit.data)) {
            Ok(()) => {
                self.stats.frames += 1;
                self.stats.bytes += size;
                self.stats.pictures += u64::from(video);
                self.stats.keyframes += u64::from(keyframe);
            }
            Err(_) => self.stats.refused += 1,
        }
    }
}

#[cfg(test)]
#[path = "frames_tests.rs"]
mod tests;
