//! The program tables: the PAT's list, each PMT's streams, which program is
//! followed and which PIDs that makes followed.

use std::collections::BTreeMap;

use super::Demuxer;
use crate::events::{DemuxEvent, Selection};
use crate::program::{self, ProgramInfo};
use crate::section::{self, Long};
use crate::sink::{PidState, Role};

/// PAT sections that may go by without the PMT of the first listed program
/// before the first listed one whose PMT has come is followed instead (a PAT
/// every 100 ms and a PMT every 400 ms is common: 32 sections is 3.2 s, far
/// past a PMT's repeat of at most 500 ms, and a capture whose first service
/// has no tables of its own gives its picture then, as go2rtc and MediaMTX's
/// "first PMT read" do at once).
pub(crate) const PMT_PATIENCE: u32 = 32;

/// PIDs a PMT or a stream may be on (0x00 to 0x0F are the standard's own).
fn usable(pid: u16) -> bool {
    (0x10..0x1FFF).contains(&pid)
}

impl Demuxer {
    /// Follows another program. What the stream says about it (its streams)
    /// is told by the next call.
    pub fn select(&mut self, selection: Selection) {
        self.selection = selection;
        self.fallback = None;
        self.refused = false;
        self.dirty = true;
    }

    /// The programs the PAT lists, with their streams once their PMT has been read.
    pub fn programs(&self) -> Vec<ProgramInfo> {
        self.programs.clone()
    }

    /// A section that is whole and whose CRC held.
    pub(super) fn on_section(&mut self, pid: u16, role: Role, whole: &[u8], events: &mut Vec<DemuxEvent>) {
        let Some(sec) = section::long(whole) else {
            self.sink.counters.bad_sections += 1;
            return;
        };
        match (role, sec.table_id) {
            _ if !sec.current => self.sink.counters.ignored_sections += 1,
            (Role::Pat, 0x00) => self.on_pat(&sec, events),
            (Role::Pmt, 0x02) => self.on_pmt(pid, &sec, events),
            _ => self.sink.counters.ignored_sections += 1,
        }
    }

    fn on_pat(&mut self, sec: &Long<'_>, events: &mut Vec<DemuxEvent>) {
        self.pats = self.pats.saturating_add(1).min(PMT_PATIENCE);
        let mut old = Vec::new();
        if self.pat_version != Some(sec.version) {
            self.pat_version = Some(sec.version);
            old = std::mem::take(&mut self.programs);
        }
        for (number, pid) in program::parse_pat(sec.body) {
            if number == 0 {
                continue; // the network PID
            }
            if let Some(known) = self.programs.iter_mut().find(|p| p.number == number) {
                if known.pmt_pid != pid {
                    *known = ProgramInfo::listed(number, pid);
                }
                continue;
            }
            if self.programs.len() >= self.sink.limits.max_programs {
                self.sink.counters.programs_dropped += 1;
                continue;
            }
            let kept = old.iter().position(|p| p.number == number && p.pmt_pid == pid).map(|i| old.swap_remove(i));
            self.programs.push(kept.unwrap_or_else(|| ProgramInfo::listed(number, pid)));
        }
        self.refollow(events);
    }

    fn on_pmt(&mut self, pid: u16, sec: &Long<'_>, events: &mut Vec<DemuxEvent>) {
        if sec.number != 0 {
            self.sink.counters.ignored_sections += 1;
            return;
        }
        let Some(listed) = self.programs.iter().position(|p| p.number == sec.extension && p.pmt_pid == pid) else {
            self.sink.counters.ignored_sections += 1;
            return;
        };
        let Some((pcr_pid, streams, left_out)) = program::parse_pmt(sec.body, self.sink.limits.max_pids) else {
            self.sink.counters.bad_sections += 1;
            return;
        };
        let info = ProgramInfo { number: sec.extension, pmt_pid: pid, version: Some(sec.version), pcr_pid, streams };
        let Some(slot) = self.programs.get_mut(listed) else { return };
        if *slot == info {
            return;
        }
        self.sink.counters.streams_dropped += left_out as u64;
        *slot = info;
        self.refollow(events);
    }

    /// The first listed program, or, when its PMT has not come in
    /// `PMT_PATIENCE` PAT sections, the first listed one whose PMT has (kept
    /// once chosen, so that the PMT arriving late does not move the stream).
    fn first_program(&mut self) -> Option<u16> {
        let first = self.programs.first()?;
        if let Some(kept) = self.fallback {
            if self.programs.iter().any(|p| p.number == kept && p.version.is_some()) {
                return Some(kept);
            }
            self.fallback = None;
        }
        if first.version.is_some() || self.pats < PMT_PATIENCE {
            return Some(first.number);
        }
        let read = self.programs.iter().find(|p| p.version.is_some()).map(|p| p.number);
        self.fallback = read;
        Some(read.unwrap_or(first.number))
    }

    /// Settles which program is followed and which PIDs that follows, and
    /// says its streams when they are not what was last said.
    pub(super) fn refollow(&mut self, events: &mut Vec<DemuxEvent>) {
        let selected = match self.selection {
            Selection::First => self.first_program(),
            Selection::Number(n) => self.programs.iter().find(|p| p.number == n).map(|p| p.number),
        };
        if selected != self.selected {
            self.selected = selected;
            self.refused = false;
            self.announced = None;
        }
        let info = selected
            .and_then(|n| self.programs.iter().find(|p| p.number == n))
            .filter(|p| p.version.is_some())
            .cloned();
        let mut want: BTreeMap<u16, (Role, u8)> = BTreeMap::new();
        want.insert(0, (Role::Pat, 0));
        for program in &self.programs {
            if usable(program.pmt_pid) {
                want.entry(program.pmt_pid).or_insert((Role::Pmt, 0));
            }
        }
        self.pcr_pid = None;
        if let Some(info) = &info {
            for stream in &info.streams {
                if usable(stream.pid) {
                    want.entry(stream.pid).or_insert((Role::Es, stream.stream_type));
                }
            }
            if let Some(pcr) = info.pcr_pid
                && usable(pcr)
            {
                want.entry(pcr).or_insert((Role::Pcr, 0));
                self.pcr_pid = Some(pcr);
            }
        }
        let gone: Vec<u16> = self.pids.keys().filter(|p| !want.contains_key(p)).copied().collect();
        for pid in gone {
            if let Some(mut state) = self.pids.remove(&pid) {
                self.sink.release(&mut state);
            }
        }
        for (pid, (role, stream_type)) in want {
            match self.pids.get_mut(&pid) {
                Some(state) => {
                    if state.role != role || state.stream_type != stream_type {
                        self.sink.release(state);
                        state.role = role;
                        state.stream_type = stream_type;
                    }
                }
                None => {
                    self.pids.insert(pid, PidState::new(role, stream_type));
                }
            }
        }
        if info != self.announced {
            self.refused = false;
            if let Some(info) = &info {
                events.push(DemuxEvent::Streams(info.clone()));
            }
            self.announced = info;
        }
    }
}
