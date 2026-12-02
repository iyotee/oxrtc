//! The demuxer's per-PID state, and what it does with a packet of a
//! stream or of a table PID: continuity, PES in progress, sections, the
//! bytes held and the counters.

use crate::assemble::{Assembly, Closed, Fault};
use crate::events::{Counters, DemuxEvent, Limits, PesPacket};
use crate::header::Header;
use crate::section::SectionAsm;

/// What a followed PID carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// The PAT (PID 0).
    Pat,
    /// A program's PMT.
    Pmt,
    /// An elementary stream of the followed program.
    Es,
    /// The followed program's clock, on a PID that carries no stream.
    Pcr,
}

/// What a continuity counter said.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Counter {
    Ok,
    /// The standard's one repeat of a packet.
    Duplicate,
    /// Packets are missing.
    Gap,
}

/// One followed PID.
#[derive(Debug)]
pub(crate) struct PidState {
    pub role: Role,
    pub stream_type: u8,
    last: Option<u8>,
    repeated: bool,
    /// Scrambled packets in a row.
    pub scrambled_run: u32,
    pub asm: Assembly,
    pub sections: SectionAsm,
}

impl PidState {
    pub(crate) fn new(role: Role, stream_type: u8) -> Self {
        Self {
            role,
            stream_type,
            last: None,
            repeated: false,
            scrambled_run: 0,
            asm: Assembly::default(),
            sections: SectionAsm::default(),
        }
    }

    /// Forgets the counter: the next packet starts a new run (the alignment
    /// was lost, and the loss is already told).
    pub(crate) fn forget(&mut self) {
        self.last = None;
        self.repeated = false;
    }

    /// Checks the continuity counter of a packet that has a payload: a counter
    /// that does not move once is a repeat (to be dropped), anything else
    /// than the next one is a break.
    pub(crate) fn counter(&mut self, counter: u8) -> Counter {
        let verdict = match self.last {
            None => Counter::Ok,
            Some(last) if last == counter && !self.repeated => Counter::Duplicate,
            Some(last) if (last + 1) & 0x0F == counter => Counter::Ok,
            Some(_) => Counter::Gap,
        };
        self.repeated = verdict == Counter::Duplicate;
        self.last = Some(counter);
        verdict
    }
}

/// The bytes and the counters of a demuxer, apart from its tables.
#[derive(Debug)]
pub(crate) struct Sink {
    pub limits: Limits,
    pub counters: Counters,
    /// Bytes of PES in progress and of the PES waiting for confirmation.
    pub held_pes: usize,
    /// Bytes of sections in progress.
    pub held_sections: usize,
    /// A PES whole by its declared length, kept until the next packet's
    /// sync byte shows the alignment held to its end.
    pub pending: Option<PesPacket>,
}

impl Sink {
    pub(crate) fn new(limits: Limits) -> Self {
        Self { limits, counters: Counters::default(), held_pes: 0, held_sections: 0, pending: None }
    }

    fn held(&self) -> usize {
        self.held_pes + self.held_sections
    }

    /// Lets the PES waiting for the alignment's confirmation go.
    pub(crate) fn confirm(&mut self, events: &mut Vec<DemuxEvent>) {
        if let Some(pes) = self.pending.take() {
            self.held_pes = self.held_pes.saturating_sub(pes.data.len());
            self.counters.pes += 1;
            events.push(DemuxEvent::Pes(pes));
        }
    }

    /// Drops the PES waiting, the alignment having been lost.
    pub(crate) fn drop_pending(&mut self) {
        if let Some(pes) = self.pending.take() {
            self.held_pes = self.held_pes.saturating_sub(pes.data.len());
            self.counters.lost_pes += 1;
        }
    }

    fn fault(&mut self, fault: Fault) {
        match fault {
            Fault::Bad => self.counters.bad_pes += 1,
            Fault::Truncated => self.counters.truncated_pes += 1,
        }
    }

    /// Gives up what a PID holds: a loss of packets.
    pub(crate) fn lose(&mut self, state: &mut PidState) {
        if state.asm.is_open() {
            self.counters.lost_pes += 1;
        }
        self.release(state);
    }

    /// Gives up what a PID holds without a loss counted (it is no longer followed).
    pub(crate) fn release(&mut self, state: &mut PidState) {
        self.held_pes = self.held_pes.saturating_sub(state.asm.len());
        state.asm.clear();
        self.held_sections = self.held_sections.saturating_sub(state.sections.len());
        state.sections.reset();
    }

    /// Takes the PES in progress as the end of what the PID sends: closed
    /// as it is (a PES of no declared length is whole when the next starts).
    fn close(&mut self, state: &mut PidState, pid: u16, events: &mut Vec<DemuxEvent>) {
        let before = state.asm.len();
        let mut bad_times = false;
        let closed = state.asm.close(pid, &mut bad_times);
        self.held_pes = self.held_pes.saturating_sub(before);
        self.counters.bad_timestamps += u64::from(bad_times);
        match closed {
            Closed::Nothing => {}
            Closed::Pes(pes) => {
                self.counters.pes += 1;
                events.push(DemuxEvent::Pes(pes));
            }
            Closed::Dropped(fault) => self.fault(fault),
        }
    }

    /// The end of the input: closes the PES in progress.
    pub(crate) fn flush(&mut self, state: &mut PidState, pid: u16, events: &mut Vec<DemuxEvent>) {
        self.close(state, pid, events);
    }

    /// A packet of an elementary stream.
    pub(crate) fn es(&mut self, state: &mut PidState, pid: u16, h: &Header<'_>, events: &mut Vec<DemuxEvent>) {
        let budget = self.limits.pes_budget();
        let result = if h.start {
            self.close(state, pid, events);
            if h.payload.len() > self.limits.max_pes_bytes {
                self.counters.oversize_pes += 1;
                return;
            }
            if self.held() + h.payload.len() > budget {
                self.counters.held_drops += 1;
                return;
            }
            let result = state.asm.start(h.payload, h.adaptation.pcr, h.adaptation.random_access);
            self.held_pes += state.asm.len();
            result
        } else {
            if !state.asm.is_open() {
                self.counters.orphan_packets += 1;
                return;
            }
            let before = state.asm.len();
            if before + h.payload.len() > self.limits.max_pes_bytes {
                self.counters.oversize_pes += 1;
                self.release(state);
                return;
            }
            if self.held() + h.payload.len() > budget {
                self.counters.held_drops += 1;
                self.release(state);
                return;
            }
            let result = state.asm.append(h.payload);
            self.held_pes = (self.held_pes + state.asm.len()).saturating_sub(before);
            result
        };
        if let Err(fault) = result {
            // The assembly gave up its bytes itself, and they were left out of the count.
            self.fault(fault);
            return;
        }
        if state.asm.is_complete() {
            // Whole by its declared length: given once the next packet shows
            // the alignment held, so that a stream with a byte lost in this
            // packet never gives a PES made with another's bytes.
            let before = state.asm.len();
            let mut bad_times = false;
            let closed = state.asm.close(pid, &mut bad_times);
            self.counters.bad_timestamps += u64::from(bad_times);
            self.held_pes = self.held_pes.saturating_sub(before);
            match closed {
                Closed::Pes(pes) => {
                    self.held_pes += pes.data.len();
                    self.confirm(events);
                    self.pending = Some(pes);
                }
                Closed::Dropped(fault) => self.fault(fault),
                Closed::Nothing => {}
            }
        }
    }

    /// A packet of a table PID: the sections it completes.
    pub(crate) fn sections(&mut self, state: &mut PidState, h: &Header<'_>, out: &mut Vec<Vec<u8>>) {
        let before = state.sections.len();
        state.sections.push(h.payload, h.start, self.limits.max_section_bytes, out, &mut self.counters);
        self.held_sections = self.held_sections.saturating_sub(before) + state.sections.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counter_allows_one_repeat() {
        let mut s = PidState::new(Role::Es, 0x1B);
        let seq: Vec<_> = [3, 4, 4, 5, 5, 5, 6, 8, 9, 9, 9].iter().map(|c| s.counter(*c)).collect();
        use Counter::*;
        assert_eq!(seq, [Ok, Ok, Duplicate, Ok, Duplicate, Gap, Ok, Gap, Ok, Duplicate, Gap]);
    }

    #[test]
    fn the_counter_wraps() {
        let mut s = PidState::new(Role::Es, 0x1B);
        assert_eq!(s.counter(15), Counter::Ok);
        assert_eq!(s.counter(0), Counter::Ok);
    }
}
