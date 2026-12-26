//! The streaming writer: frames in, packets out, for a stream that goes on
//! (`stream.ts`, SRT, UDP, a recording): the tables again every 100 ms and
//! before every keyframe, a clock reference at least every 40 ms (alone in
//! its packet when the pictures are sparse), a discontinuity marked when the
//! source restarts, null packets for a constant rate.
//!
//! [`crate::Writer`] stays what HLS segments are made of, byte for byte: it
//! writes the tables when asked and the clock in the PES of one track.

use bytes::Bytes;
use oxrtc_core::{Frame, TrackInfo};

use crate::es::Es;
use crate::layout::{Layout, Track};
use crate::mux_types::{MuxCounters, MuxOptions};
use crate::packet::{self, Marks, Pid};
use crate::pes::TIME_MASK;
use crate::psi::{self, Entry};
use crate::{CLOCK, PACKET_SIZE, PMT_PID, TsError};

/// A gap or a step back of this many 90 kHz ticks (30 s) in the times of
/// the frames is a source that restarted, not a source that is slow: it
/// is written as a discontinuity, never as thousands of filler packets.
const JUMP: u64 = 30 * CLOCK as u64;

/// The most null packets one call adds (a constant rate that fell behind
/// by more than this forgives the rest).
const MAX_PADDING: u64 = 20_000;

/// What the cadences remember, in 90 kHz ticks of stream time.
#[derive(Debug, Clone, Default)]
struct Clock {
    /// Nothing written since the start or since a restart: the tables and
    /// a clock reference come first.
    fresh: bool,
    last_pcr: u64,
    last_tables: u64,
    /// A restart is asked: a discontinuity, and the PMT's version moved on
    /// when `bump`.
    pending: Option<bool>,
    /// Where the constant rate counts from, and the packets written since.
    origin: u64,
    sent: u64,
    /// Null packets added by the call in progress.
    padded: u64,
}

/// An MPEG-TS writer for a stream that goes on. One program, a PID per
/// track from [`crate::FIRST_PID`]; a new track list takes a new writer.
#[derive(Debug, Clone)]
pub struct StreamMux {
    tracks: Vec<Track>,
    pcr: usize,
    entries: Vec<Entry>,
    pat: Pid,
    pmt: Pid,
    pat_section: Vec<u8>,
    pmt_section: Vec<u8>,
    version: u8,
    options: MuxOptions,
    delay: u64,
    clock: Clock,
    counters: MuxCounters,
}

impl StreamMux {
    /// Whether [`StreamMux::new`] takes this track under `options`: what [`crate::supported`]
    /// takes, and G.711 (8 kHz mono) when [`MuxOptions::g711`] is set.
    pub fn supports(track: &TrackInfo, options: &MuxOptions) -> bool {
        Es::of_stream(track, options.g711).is_ok()
    }

    /// A writer for `tracks`, each [`StreamMux::supports`]ed, with `options`.
    /// A track the container cannot carry is refused with the reason.
    pub fn new(tracks: &[TrackInfo], options: MuxOptions) -> Result<Self, TsError> {
        options.check()?;
        let layout = Layout::build(tracks, |track| Es::of_stream(track, options.g711))?;
        let pcr_pid = layout.pcr_pid();
        Ok(Self {
            pat_section: psi::pat(PMT_PID),
            pmt_section: psi::pmt(pcr_pid, &layout.entries),
            pcr: layout.pcr,
            tracks: layout.tracks,
            entries: layout.entries,
            pat: Pid::new(0),
            pmt: Pid::new(PMT_PID),
            version: 0,
            delay: u64::from(options.muxdelay_ms) * u64::from(CLOCK) / 1000,
            options,
            clock: Clock { fresh: true, ..Clock::default() },
            counters: MuxCounters::default(),
        })
    }

    /// The PID of each track, in track order.
    pub fn pids(&self) -> Vec<u16> {
        self.tracks.iter().map(|t| t.pid.pid).collect()
    }

    /// The options it was made with.
    pub fn options(&self) -> MuxOptions {
        self.options
    }

    /// What it has written.
    pub fn counters(&self) -> MuxCounters {
        self.counters
    }

    /// The PAT and the PMT now, one packet each, for the start of a file or
    /// of a segment; the cadence goes on as it was.
    pub fn tables(&mut self) -> Bytes {
        let mut out = Vec::with_capacity(2 * PACKET_SIZE);
        self.write_tables(&mut out);
        self.counters.packets += 2;
        self.clock.sent += 2;
        Bytes::from(out)
    }

    /// The source restarted (its times start again): the next frame is
    /// written behind new tables (the PMT's version moved on) and a clock
    /// reference marked as a discontinuity, so that a receiver follows the
    /// jump instead of stalling. The continuity counters run on.
    pub fn mark_discontinuity(&mut self) {
        self.clock.pending = Some(true);
    }

    /// The packets of a frame of track `track`, decoded at its presentation
    /// time, behind whatever the cadences owe: see [`StreamMux::push_decoded`].
    pub fn push(&mut self, track: usize, frame: &Frame) -> Result<Bytes, TsError> {
        self.push_decoded(track, frame, frame.pts)
    }

    /// [`StreamMux::push`] for a frame whose decode time `dts` differs from
    /// its presentation time (B-frames). Times are in the track's clock and
    /// never negative; frames come in decode order across the tracks, within
    /// the skew `muxdelay` absorbs. The bytes are whole packets: the tables
    /// when they are due or a keyframe starts, clock-only packets for the
    /// gap since the last reference, then the frame. A refused frame
    /// changes nothing and writes nothing.
    pub fn push_decoded(&mut self, track: usize, frame: &Frame, dts: i64) -> Result<Bytes, TsError> {
        let built =
            match self.tracks.get(track).ok_or(TsError::NoTrack(track)).and_then(|t| t.built(frame, dts, self.delay)) {
                Ok(built) => built,
                Err(e) => {
                    self.counters.refused += 1;
                    return Err(e);
                }
            };
        // Nothing below can fail: the state changes only for a frame taken.
        let video = self.tracks.get(track).is_some_and(|t| t.es.video());
        let at = built.dts90;
        let mut out = Vec::with_capacity(built.pes.len() + 4 * PACKET_SIZE);
        let mut discontinuity = false;
        self.clock.padded = 0;
        if !self.clock.fresh && self.jumped(at) {
            self.clock.pending.get_or_insert(false);
        }
        if self.clock.fresh || self.clock.pending.is_some() {
            discontinuity = self.restart(&mut out, at);
            self.clock.fresh = false;
            if track != self.pcr {
                self.pcr_only(&mut out, at, discontinuity);
                discontinuity = false;
            }
        } else {
            self.advance(&mut out, at);
            if video && frame.keyframe && self.options.tables_at_keyframes {
                self.pad_to(&mut out, at);
                self.write_tables(&mut out);
                self.clock.last_tables = self.clock.last_tables.max(at);
            }
        }
        self.pad_to(&mut out, at);
        let marks = Marks {
            pcr: (track == self.pcr).then(|| self.clock.last_pcr.max(at)),
            random_access: if video { frame.keyframe } else { track == self.pcr },
            discontinuity: discontinuity && track == self.pcr,
        };
        if let Some(pcr) = marks.pcr {
            self.clock.last_pcr = pcr;
        }
        let pcr = marks.pcr.map(|p| p & TIME_MASK);
        if let Some(state) = self.tracks.get_mut(track) {
            state.pid.pes(&mut out, &built.pes, Marks { pcr, ..marks });
        }
        self.counters.frames += 1;
        self.account(&out);
        Ok(Bytes::from(out))
    }

    /// Whether `at` is a source that restarted: far from the last clock reference.
    fn jumped(&self, at: u64) -> bool {
        at > self.clock.last_pcr + JUMP || at + JUMP < self.clock.last_pcr
    }

    /// Begins again at `at`: the tables first (the PMT's version up when a
    /// restart was asked for), the constant rate counted from here. Whether
    /// the clock reference to come is a discontinuity.
    fn restart(&mut self, out: &mut Vec<u8>, at: u64) -> bool {
        let asked = self.clock.pending.take();
        let discontinuity = asked.is_some();
        if asked == Some(true) {
            self.version = (self.version + 1) & 0x1F;
            self.pmt_section = psi::pmt_version(self.tracks_pcr_pid(), &self.entries, self.version);
        }
        if discontinuity {
            self.counters.discontinuities += 1;
        }
        self.clock.origin = at;
        self.clock.sent = 0;
        self.write_tables(out);
        self.clock.last_tables = at;
        self.clock.last_pcr = at;
        discontinuity
    }

    fn tracks_pcr_pid(&self) -> u16 {
        self.tracks.get(self.pcr).map_or(0, |t| t.pid.pid)
    }

    /// Writes what the cadences owe before a frame at `at`: a clock-only
    /// packet each time the spacing would pass the limit, the tables each
    /// time their period is up, in the order of their times.
    fn advance(&mut self, out: &mut Vec<u8>, at: u64) {
        let pcr_step = u64::from(self.options.pcr_period_ms) * u64::from(CLOCK) / 1000;
        let pat_step = u64::from(self.options.pat_period_ms) * u64::from(CLOCK) / 1000;
        // The gap is under JUMP (30 s), the steps over 0.9 s of ticks each
        // 10 ms: a bound of its own, whatever the options.
        for _ in 0..8192 {
            let next_pcr = self.clock.last_pcr + pcr_step;
            let next_tables = if pat_step == 0 { u64::MAX } else { self.clock.last_tables + pat_step };
            let next = next_pcr.min(next_tables);
            if next >= at {
                break;
            }
            self.pad_to(out, next);
            if next_pcr <= next_tables {
                self.pcr_only(out, next_pcr, false);
                self.clock.last_pcr = next_pcr;
            } else {
                self.write_tables(out);
                self.clock.last_tables = next_tables;
            }
        }
    }

    fn pcr_only(&mut self, out: &mut Vec<u8>, at: u64, discontinuity: bool) {
        let at = at.max(self.clock.last_pcr);
        if let Some(state) = self.tracks.get_mut(self.pcr) {
            state.pid.pcr_only(out, at & TIME_MASK, discontinuity);
        }
        self.clock.last_pcr = at;
        self.counters.clock_only += 1;
    }

    fn write_tables(&mut self, out: &mut Vec<u8>) {
        self.pat.section(out, &self.pat_section);
        self.pmt.section(out, &self.pmt_section);
        self.counters.tables += 1;
    }

    /// Null packets until the constant rate's count of packets at `at`.
    fn pad_to(&mut self, out: &mut Vec<u8>, at: u64) {
        let Some(rate) = self.options.muxrate else { return };
        let ticks = u128::from(at.saturating_sub(self.clock.origin));
        let want = ticks * u128::from(rate) / (8 * PACKET_SIZE as u128 * u128::from(CLOCK));
        let have = u128::from(self.clock.sent) + (out.len() / PACKET_SIZE) as u128;
        let owed = u64::try_from(want.saturating_sub(have)).unwrap_or(u64::MAX);
        let padded = owed.min(MAX_PADDING.saturating_sub(self.clock.padded));
        for _ in 0..padded {
            packet::null(out);
        }
        self.counters.nulls += padded;
        self.clock.padded += padded;
        if owed > padded {
            // Forgive what is left: the rate counts from a later origin.
            let forgiven = u128::from(owed - padded) * 8 * PACKET_SIZE as u128 * u128::from(CLOCK) / u128::from(rate);
            self.clock.origin += u64::try_from(forgiven).unwrap_or(0);
        }
    }

    fn account(&mut self, out: &[u8]) {
        let packets = (out.len() / PACKET_SIZE) as u64;
        self.clock.sent += packets;
        self.counters.packets += packets;
    }
}

#[cfg(test)]
#[path = "mux_tests.rs"]
mod tests;
