//! A transport stream's bytes in, the core's tracks and frames out.
//!
//! [`TsSource`] is the [`Demuxer`] with a reader per elementary stream
//! ([`crate::es_read`]): bytes in any pieces give the same events. It does no
//! I/O and has no clock of its own: how long it waits for a stream to show
//! itself is measured on the stream's times, and [`TsSource::give_up_probing`]
//! is the caller's timer for a stream that stopped.
//!
//! The tracks are announced when every stream of the program has given its
//! first frame, or when `probe_ms` of the stream have gone by, or `probe_bytes`
//! are held. A picture stream that is sending and has not given a frame yet (a
//! reader that joins between two keyframes waits for the parameter sets) is
//! waited for longer, `video_probe_ms`: announced without it, a viewer that
//! starts then gets the sound alone. The frames the frames read meanwhile are held and given after. A stream that
//! shows itself later is added to the end of the tracks, which are said again
//! with the indices of the ones that stay unchanged.

use std::collections::BTreeSet;

use oxrtc_core::TrackInfo;

use crate::clock::{Clock, to_rate};
use crate::demux::Demuxer;
use crate::es_read::{Build, EsReader, Out, Stamp, Unit, build};
use crate::events::{DemuxEvent, PesPacket, Selection};
use crate::program::{ProgramInfo, StreamInfo};
use crate::source_types::{NO_SUPPORTED_CODEC, SourceCounters, SourceEvent, SourceLimits};
use crate::{Counters, Limits};

/// One stream the source reads.
#[derive(Debug)]
struct Slot {
    pid: u16,
    /// What the PMT said of it: another one means another stream.
    signature: Vec<u8>,
    reader: Box<dyn EsReader>,
    info: Option<TrackInfo>,
    dead: bool,
    video: bool,
    /// A PES of it has been read.
    fed: bool,
}

fn signature(stream: &StreamInfo) -> Vec<u8> {
    let mut sig = vec![stream.stream_type];
    sig.extend_from_slice(&stream.registration.unwrap_or_default());
    sig.extend_from_slice(&stream.descriptors);
    sig
}

/// A transport stream read as tracks and frames.
#[derive(Debug)]
pub struct TsSource {
    demux: Demuxer,
    limits: SourceLimits,
    clock: Clock,
    slots: Vec<Slot>,
    /// The PIDs of the announced tracks, by index.
    tracks: Vec<u16>,
    announced: bool,
    held: Vec<(u16, Unit)>,
    held_bytes: usize,
    origin: Option<i64>,
    probe_from: Option<i64>,
    latest: i64,
    skipped: BTreeSet<u16>,
    failed: bool,
    counters: SourceCounters,
    found: Vec<DemuxEvent>,
    outs: Vec<Out>,
}

impl Default for TsSource {
    fn default() -> Self {
        Self::new()
    }
}

impl TsSource {
    /// A source with the default limits.
    pub fn new() -> Self {
        Self::with_limits(SourceLimits::default())
    }

    /// A source with these limits (each moved into the range it can honour).
    pub fn with_limits(limits: SourceLimits) -> Self {
        let limits = limits.clamped();
        Self {
            demux: Demuxer::with_limits(limits.demux.clone()),
            limits,
            clock: Clock::default(),
            slots: Vec::new(),
            tracks: Vec::new(),
            announced: false,
            held: Vec::new(),
            held_bytes: 0,
            origin: None,
            probe_from: None,
            latest: 0,
            skipped: BTreeSet::new(),
            failed: false,
            counters: SourceCounters::default(),
            found: Vec::new(),
            outs: Vec::new(),
        }
    }

    /// What the source has dropped.
    pub fn counters(&self) -> &SourceCounters {
        &self.counters
    }

    /// What the demuxer under it has seen and dropped.
    pub fn demux_counters(&self) -> &Counters {
        self.demux.counters()
    }

    /// The limits in force.
    pub fn limits(&self) -> &SourceLimits {
        &self.limits
    }

    /// The demuxer's limits in force.
    pub fn demux_limits(&self) -> &Limits {
        self.demux.limits()
    }

    /// Bytes held between calls: what the demuxer has not completed and the frames kept while the
    /// tracks are not announced.
    pub fn held_bytes(&self) -> usize {
        self.demux.held_bytes().saturating_add(self.held_bytes)
    }

    /// The program followed, once the PAT has named it.
    pub fn selected(&self) -> Option<u16> {
        self.demux.selected()
    }

    /// Reads `data`, appending what it completes to `events`. The bytes of
    /// successive calls are one stream: where a call ends does not matter.
    pub fn push(&mut self, data: &[u8], events: &mut Vec<SourceEvent>) {
        let mut found = std::mem::take(&mut self.found);
        self.demux.push(data, &mut found);
        self.run(&mut found, events);
        self.found = found;
    }

    /// The end of the stream: every picture and frame still held is completed
    /// and given, and the tracks are announced if they were not.
    pub fn finish(&mut self, events: &mut Vec<SourceEvent>) {
        let mut found = std::mem::take(&mut self.found);
        self.demux.finish(&mut found);
        self.run(&mut found, events);
        self.found = found;
        for index in 0..self.slots.len() {
            let mut outs = std::mem::take(&mut self.outs);
            if let Some(slot) = self.slots.get_mut(index)
                && !slot.dead
            {
                slot.reader.finish(&mut outs, &mut self.counters);
            }
            self.drain(index, &mut outs, events);
            self.outs = outs;
        }
        self.announce_if_ready(true, events);
    }

    /// The caller's timer: the stream stopped before it showed every stream of
    /// its program. The tracks that are ready are announced now, if they were not.
    pub fn give_up_probing(&mut self, events: &mut Vec<SourceEvent>) {
        self.announce_if_ready(true, events);
    }

    /// Follows another program: its streams are told with the next call
    /// (see [`Demuxer::select`]).
    pub fn select(&mut self, selection: Selection) {
        self.demux.select(selection);
    }

    fn run(&mut self, found: &mut Vec<DemuxEvent>, events: &mut Vec<SourceEvent>) {
        for event in found.drain(..) {
            match event {
                DemuxEvent::Streams(info) => self.streams(&info, events),
                DemuxEvent::Pes(pes) => self.pes(&pes, events),
                DemuxEvent::Pcr { .. } => {}
                DemuxEvent::Discontinuity { pid, announced } => {
                    if announced {
                        self.clock.rebase();
                    }
                    if let Some(index) = self.slots.iter().position(|s| s.pid == pid) {
                        let mut outs = std::mem::take(&mut self.outs);
                        if let Some(slot) = self.slots.get_mut(index) {
                            slot.reader.reset(&mut outs, &mut self.counters);
                        }
                        self.drain(index, &mut outs, events);
                        self.outs = outs;
                        events.push(SourceEvent::Discontinuity { pid, announced });
                    }
                }
                DemuxEvent::Refused { program, reason } => events.push(SourceEvent::Refused { program, reason }),
            }
        }
    }

    fn streams(&mut self, info: &ProgramInfo, events: &mut Vec<SourceEvent>) {
        let mut old = std::mem::take(&mut self.slots);
        for (i, stream) in info.streams.iter().enumerate() {
            let sig = signature(stream);
            if let Some(at) = old.iter().position(|s| s.pid == stream.pid && s.signature == sig) {
                self.slots.push(old.swap_remove(at));
                continue;
            }
            match build(stream, &self.limits) {
                Build::Read(reader) => {
                    self.skipped.remove(&stream.pid);
                    let video = stream.kind.is_video();
                    let slot =
                        Slot { pid: stream.pid, signature: sig, reader, info: None, dead: false, video, fed: false };
                    self.slots.push(slot);
                }
                Build::Skip => {
                    if self.skipped.insert(stream.pid) {
                        events.push(SourceEvent::Skipped {
                            index: u8::try_from(i + 1).unwrap_or(u8::MAX),
                            pid: stream.pid,
                            stream_type: stream.stream_type,
                            kind: stream.kind,
                        });
                    }
                }
            }
        }
        if self.slots.is_empty() {
            if !self.failed {
                self.failed = true;
                events.push(SourceEvent::Failed { reason: NO_SUPPORTED_CODEC });
            }
        } else {
            self.failed = false;
        }
        let before = self.tracks.len();
        self.tracks.retain(|pid| self.slots.iter().any(|s| s.pid == *pid));
        if self.announced && self.tracks.len() != before {
            self.announce(events);
        }
    }

    fn pes(&mut self, pes: &PesPacket, events: &mut Vec<SourceEvent>) {
        let Some(index) = self.slots.iter().position(|s| s.pid == pes.pid && !s.dead) else {
            self.counters.ignored_pes += 1;
            return;
        };
        // The decode time first: a jump of the clock is closed on the time
        // that orders the stream, and the presentation time keeps its lead.
        let dts = pes.dts.map(|t| self.clock.map(t));
        let pts = pes.pts.map(|t| self.clock.map(t));
        self.counters.clock_jumps = self.clock.jumps();
        if let Some(t) = dts.or(pts) {
            self.probe_from.get_or_insert(t);
            self.latest = self.latest.max(t);
        }
        let mut outs = std::mem::take(&mut self.outs);
        if let Some(slot) = self.slots.get_mut(index) {
            slot.fed = true;
            slot.reader.push(Stamp { pts, dts }, &pes.data, &mut outs, &mut self.counters);
        }
        self.drain(index, &mut outs, events);
        self.outs = outs;
        self.announce_if_ready(false, events);
    }

    /// What a reader said, in order.
    fn drain(&mut self, index: usize, outs: &mut Vec<Out>, events: &mut Vec<SourceEvent>) {
        let Some(pid) = self.slots.get(index).map(|s| s.pid) else {
            outs.clear();
            return;
        };
        for out in outs.drain(..) {
            match out {
                Out::Track(info) => {
                    if let Some(slot) = self.slots.get_mut(index) {
                        slot.info = Some(info.clone());
                    }
                    if let Some(track) = self.tracks.iter().position(|p| *p == pid) {
                        events.push(SourceEvent::TrackChanged { track: u8::try_from(track).unwrap_or(u8::MAX), info });
                    }
                }
                Out::Unit(unit) => match self.tracks.iter().position(|p| *p == pid) {
                    Some(track) if self.announced => self.emit(track, index, &unit, events),
                    _ => {
                        self.held_bytes += unit.data.len();
                        self.held.push((pid, unit));
                    }
                },
                Out::Unreadable(reason) => {
                    if let Some(slot) = self.slots.get_mut(index) {
                        slot.dead = true;
                    }
                    events.push(SourceEvent::Unreadable { pid, reason });
                    let before = self.tracks.len();
                    self.tracks.retain(|p| *p != pid);
                    if self.announced && self.tracks.len() != before {
                        self.announce(events);
                    }
                }
            }
        }
    }

    fn emit(&mut self, track: usize, slot: usize, unit: &Unit, events: &mut Vec<SourceEvent>) {
        let Some(rate) = self.slots.get(slot).and_then(|s| s.info.as_ref()).map(|i| i.clock_rate) else { return };
        let origin = self.origin.unwrap_or(0);
        let mut pts = to_rate(unit.pts - origin, rate).saturating_add(unit.offset);
        if pts < 0 {
            pts = 0;
            self.counters.early_times += 1;
        }
        // Further frames of a PES follow the first by their own length, their
        // decode times too.
        let dts = unit.dts.map(|d| to_rate(d - origin, rate).saturating_add(unit.offset).clamp(0, pts));
        self.counters.frames += 1;
        events.push(SourceEvent::Frame {
            track: u8::try_from(track).unwrap_or(u8::MAX),
            pts,
            dts,
            keyframe: unit.keyframe,
            recovery_point: unit.recovery_point,
            data: unit.data.clone(),
        });
    }

    /// Announces the tracks when the rule says so (`force`: whatever is ready).
    fn announce_if_ready(&mut self, force: bool, events: &mut Vec<SourceEvent>) {
        let ready = |s: &Slot| s.info.is_some() && !s.dead;
        let live = self.slots.iter().filter(|s| !s.dead).count();
        let ready_now = self.slots.iter().filter(|s| ready(s)).count();
        if ready_now == 0 {
            return;
        }
        let go = if self.announced {
            self.slots.iter().any(|s| ready(s) && !self.tracks.contains(&s.pid))
        } else {
            let picture_due = self.slots.iter().any(|s| s.video && s.fed && !s.dead && s.info.is_none());
            let probe = self.limits.probe_ms;
            let probe = if picture_due { probe.max(self.limits.video_probe_ms) } else { probe };
            let waited = self.probe_from.is_some_and(|from| self.latest - from >= i64::from(probe) * 90);
            force || ready_now == live || waited || self.held_bytes >= self.limits.probe_bytes
        };
        if go {
            self.announce(events);
        }
    }

    fn announce(&mut self, events: &mut Vec<SourceEvent>) {
        let slots = &self.slots;
        self.tracks.retain(|pid| slots.iter().any(|s| s.pid == *pid && s.info.is_some() && !s.dead));
        for slot in slots {
            if slot.info.is_some() && !slot.dead && !self.tracks.contains(&slot.pid) {
                self.tracks.push(slot.pid);
            }
        }
        if self.origin.is_none() {
            let earliest = self.held.iter().flat_map(|(_, u)| [Some(u.pts), u.dts]).flatten().min();
            self.origin = earliest.or(self.probe_from);
        }
        let infos: Vec<TrackInfo> = self
            .tracks
            .iter()
            .filter_map(|pid| self.slots.iter().find(|s| s.pid == *pid).and_then(|s| s.info.clone()))
            .collect();
        events.push(SourceEvent::Tracks(infos));
        self.announced = true;
        self.held_bytes = 0;
        for (pid, unit) in std::mem::take(&mut self.held) {
            let track = self.tracks.iter().position(|p| *p == pid);
            let slot = self.slots.iter().position(|s| s.pid == pid);
            match track.zip(slot) {
                Some((track, slot)) => self.emit(track, slot, &unit, events),
                None => self.counters.probe_drops += 1,
            }
        }
    }
}
