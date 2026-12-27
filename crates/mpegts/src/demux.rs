//! The incremental MPEG-TS demuxer: bytes in, in any pieces, events out.
//!
//! `Demuxer::push` takes whatever bytes arrive (one byte, a datagram, a
//! 64 KiB read) and appends what they complete to a vector of
//! [`DemuxEvent`]s; the events are the same, in the same order, whatever the
//! pieces. What it reads, and what it does with what is wrong:
//!
//! - **Alignment.** Packets of 188 bytes, of 192 (M2TS: four bytes of
//!   `TP_extra_header` before each) and of 204 (Reed-Solomon bytes after
//!   each) are told apart by the sync bytes: five in a row at one stride
//!   before it is believed. When the sync byte is not where it should be, the
//!   PES in progress on every stream are dropped (a stream whose bytes
//!   shifted is never delivered), the loss is counted, and the next three
//!   sync bytes at the stride it had (five at another) are the new alignment.
//! - **Packets.** Transport errors, packets with an adaptation field that
//!   does not fit and scrambled packets are dropped and counted; null
//!   packets are skipped. A continuity counter that repeats once is the
//!   standard's duplicate and is dropped; any other break is a
//!   [`DemuxEvent::Discontinuity`] and the PES in progress on that PID is
//!   dropped, never delivered corrupt. A sender's own
//!   `discontinuity_indicator` is told as announced.
//! - **Tables.** The PAT (with several programs; program 0, the network, is
//!   not one), every program's PMT, sections spread over packets, their CRC
//!   checked, their version and `current_next_indicator` honoured. One
//!   program is followed ([`Demuxer::select`]); a new PMT version, or other
//!   contents under the same version, says [`DemuxEvent::Streams`] again. The
//!   first program listed is followed, unless its PMT is still missing after
//!   32 PAT sections (a capture without that service's tables): then the
//!   first listed one whose PMT has been read, and it is kept.
//! - **PES.** Put back together per PID from the packet that starts it:
//!   closed at the next start when it declared no length, as soon as the
//!   declared length is reached otherwise (given when the next packet shows
//!   the alignment held). Times are read with their marker bits and kept as
//!   33 bits. [`Demuxer::finish`] closes the one still open.
//!
//! Everything is bounded by [`Limits`], and every drop is a counter.

mod sync;
mod tables;

use std::collections::BTreeMap;

use crate::PACKET_SIZE;
use crate::events::{Counters, DemuxEvent, Limits, Refusal, Selection};
use crate::header;
use crate::program::ProgramInfo;
use crate::sink::{Counter, PidState, Role, Sink};

/// The byte every packet starts with.
const SYNC: u8 = 0x47;

/// The PID of null packets.
const NULL_PID: u16 = 0x1FFF;

/// Bytes taken from one call at a time: what a call holds besides its input.
const SLICE: usize = 64 * 1024;

/// An MPEG-TS demuxer.
#[derive(Debug)]
pub struct Demuxer {
    sink: Sink,
    pids: BTreeMap<u16, PidState>,
    /// Bytes read but not decided on: a packet's start, or sync bytes to count.
    carry: Vec<u8>,
    /// Bytes to skip before the next packet (the stride's bytes after the 188).
    skip: usize,
    /// The distance from a packet's first byte to the next one's, once found.
    stride: Option<usize>,
    /// The stride that was lost, being looked for again.
    resync: Option<usize>,
    programs: Vec<ProgramInfo>,
    pat_version: Option<u8>,
    /// PAT sections read, up to `PMT_PATIENCE` (what is waited for the first program's PMT).
    pats: u32,
    /// The program followed in place of a first one whose PMT never came.
    fallback: Option<u16>,
    selection: Selection,
    selected: Option<u16>,
    /// The last `Streams` event's contents.
    announced: Option<ProgramInfo>,
    pcr_pid: Option<u16>,
    refused: bool,
    /// The selection changed and the streams wait to be told.
    dirty: bool,
}

impl Default for Demuxer {
    fn default() -> Self {
        Self::new()
    }
}

impl Demuxer {
    /// A demuxer with the default [`Limits`], following the first program.
    pub fn new() -> Self {
        Self::with_limits(Limits::default())
    }

    /// A demuxer with these limits (each moved into the range it can honour).
    pub fn with_limits(limits: Limits) -> Self {
        let mut pids = BTreeMap::new();
        pids.insert(0, PidState::new(Role::Pat, 0));
        Self {
            sink: Sink::new(limits.clamped()),
            pids,
            carry: Vec::new(),
            skip: 0,
            stride: None,
            resync: None,
            programs: Vec::new(),
            pat_version: None,
            pats: 0,
            fallback: None,
            selection: Selection::First,
            selected: None,
            announced: None,
            pcr_pid: None,
            refused: false,
            dirty: false,
        }
    }

    /// What has been seen and dropped.
    pub fn counters(&self) -> &Counters {
        &self.sink.counters
    }

    /// The limits in force.
    pub fn limits(&self) -> &Limits {
        &self.sink.limits
    }

    /// The bytes held: PES and sections in progress, a PES waiting for the
    /// alignment to be confirmed, and the bytes not yet decided on. Never over
    /// [`Limits::max_held_bytes`].
    pub fn held_bytes(&self) -> usize {
        self.sink.held_pes + self.sink.held_sections + self.carry.len()
    }

    /// The distance between packets' first bytes (188, 192 or 204), once found.
    pub fn stride(&self) -> Option<usize> {
        self.stride
    }

    /// The program being followed, once the PAT has named it.
    pub fn selected(&self) -> Option<u16> {
        self.selected
    }

    /// Reads `data`, appending what it completes to `events`. The bytes of
    /// successive calls are one stream: where a call ends does not matter.
    pub fn push(&mut self, data: &[u8], events: &mut Vec<DemuxEvent>) {
        self.settle(events);
        for slice in data.chunks(SLICE) {
            if self.carry.is_empty() {
                let used = self.run(slice, false, events);
                self.carry.extend_from_slice(slice.get(used..).unwrap_or_default());
            } else {
                let mut carry = std::mem::take(&mut self.carry);
                carry.extend_from_slice(slice);
                let used = self.run(&carry, false, events);
                carry.drain(..used.min(carry.len()));
                self.carry = carry;
            }
        }
    }

    /// The end of the stream: what is left is decided as it stands, and the
    /// PES still open is closed (a PES of no declared length is whole when the
    /// stream ends). The tables are kept: bytes pushed after are another
    /// stream, whose alignment is looked for again.
    pub fn finish(&mut self, events: &mut Vec<DemuxEvent>) {
        self.settle(events);
        let carry = std::mem::take(&mut self.carry);
        let used = self.run(&carry, true, events);
        self.sink.counters.skipped_bytes += carry.len().saturating_sub(used) as u64;
        self.sink.confirm(events);
        for (pid, state) in &mut self.pids {
            if state.role == Role::Es {
                self.sink.flush(state, *pid, events);
            }
            self.sink.release(state);
            state.forget();
        }
        self.skip = 0;
        self.stride = None;
        self.resync = None;
    }

    fn settle(&mut self, events: &mut Vec<DemuxEvent>) {
        if self.dirty {
            self.dirty = false;
            self.refollow(events);
        }
    }

    /// Reads the packets in `data`; the number of bytes used. What is left
    /// (less than a packet, or sync bytes not yet counted) goes with the next
    /// call's. `end` says that nothing follows.
    fn run(&mut self, data: &[u8], end: bool, events: &mut Vec<DemuxEvent>) -> usize {
        let mut at = 0;
        loop {
            if self.skip > 0 {
                let n = self.skip.min(data.len().saturating_sub(at));
                at += n;
                self.skip -= n;
                if self.skip > 0 {
                    return at;
                }
            }
            let Some(stride) = self.stride else {
                match self.scan(data, at, end) {
                    sync::Scan::Locked(i) => {
                        at = i;
                        continue;
                    }
                    sync::Scan::Wait(i) => return i,
                }
            };
            let Some(&first) = data.get(at) else { return at };
            if first != SYNC {
                self.lose_sync(stride, events);
                continue;
            }
            // The alignment held to here: what was whole before may go.
            self.sink.confirm(events);
            let Some(packet) = data.get(at..at + PACKET_SIZE) else { return at };
            self.packet(packet, events);
            at += PACKET_SIZE;
            self.skip = stride - PACKET_SIZE;
        }
    }

    /// The sync byte was not where the stride said: what was in progress may
    /// have been made of shifted bytes.
    fn lose_sync(&mut self, stride: usize, events: &mut Vec<DemuxEvent>) {
        self.sink.counters.sync_losses += 1;
        self.resync = Some(stride);
        self.stride = None;
        self.sink.drop_pending();
        for (pid, state) in &mut self.pids {
            self.sink.lose(state);
            state.forget();
            if matches!(state.role, Role::Es | Role::Pcr) {
                events.push(DemuxEvent::Discontinuity { pid: *pid, announced: false });
            }
        }
    }

    fn packet(&mut self, packet: &[u8], events: &mut Vec<DemuxEvent>) {
        let sink = &mut self.sink;
        sink.counters.packets += 1;
        let Some(h) = header::parse(packet) else {
            sink.counters.bad_packets += 1;
            return;
        };
        if h.error {
            sink.counters.tei_packets += 1;
            return;
        }
        if h.pid == NULL_PID {
            sink.counters.null_packets += 1;
            return;
        }
        let Some(state) = self.pids.get_mut(&h.pid) else {
            sink.counters.ignored_packets += 1;
            return;
        };
        if state.role == Role::Es && self.refused {
            sink.counters.refused_packets += 1;
            return;
        }
        let mut lost = false;
        if h.has_payload {
            match state.counter(h.counter) {
                Counter::Duplicate => {
                    sink.counters.duplicates += 1;
                    return;
                }
                Counter::Gap => {
                    sink.counters.discontinuities += 1;
                    lost = true;
                }
                Counter::Ok => {}
            }
        }
        if lost {
            sink.lose(state);
        }
        let followed = matches!(state.role, Role::Es | Role::Pcr);
        if followed && (lost || h.adaptation.discontinuity) {
            events.push(DemuxEvent::Discontinuity { pid: h.pid, announced: h.adaptation.discontinuity });
        }
        if let Some(value) = h.adaptation.pcr
            && Some(h.pid) == self.pcr_pid
        {
            events.push(DemuxEvent::Pcr { pid: h.pid, value });
        }
        if !h.has_payload {
            return;
        }
        if h.scrambling != 0 {
            sink.counters.scrambled_packets += 1;
            state.scrambled_run += 1;
            sink.lose(state);
            if state.role == Role::Es && state.scrambled_run >= sink.limits.max_scrambled_run && !self.refused {
                self.refused = true;
                let program = self.selected.unwrap_or(0);
                events.push(DemuxEvent::Refused { program, reason: Refusal::Scrambled });
            }
            return;
        }
        state.scrambled_run = 0;
        match state.role {
            Role::Pcr => {}
            Role::Es => sink.es(state, h.pid, &h, events),
            Role::Pat | Role::Pmt => {
                let role = state.role;
                let mut sections = Vec::new();
                sink.sections(state, &h, &mut sections);
                for whole in sections {
                    self.on_section(h.pid, role, &whole, events);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "demux_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "demux_limits_tests.rs"]
mod limits_tests;

#[cfg(test)]
#[path = "demux_robust_tests.rs"]
mod robust_tests;
