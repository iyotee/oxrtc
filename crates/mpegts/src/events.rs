//! What the demuxer is given to bound it, what it counts, and what it says.

use bytes::Bytes;

use crate::program::ProgramInfo;

/// The largest section the demuxer will hold (a private section's limit; a
/// PAT or PMT is far under it).
pub const MAX_SECTION_BYTES: usize = 4096;

/// The bounds of one demuxer. Each is a hard limit with a counter in
/// [`Counters`]; a value outside the range the demuxer can honour is moved
/// into it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Largest PES put back together (32 MiB): a longer one is dropped, and the
    /// PID waits for its next start.
    pub max_pes_bytes: usize,
    /// Most streams followed in a program (32): the PMT's later ones are left out.
    pub max_pids: usize,
    /// Most programs listed from the PAT (64).
    pub max_programs: usize,
    /// Largest section (4096): a longer one is dropped.
    pub max_section_bytes: usize,
    /// Most bytes held in all: the PES and the sections in progress, the PES
    /// not yet confirmed, and the bytes of the last call not yet used (64 MiB).
    pub max_held_bytes: usize,
    /// Scrambled packets in a row on one followed stream before its program is
    /// refused (32).
    pub max_scrambled_run: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_pes_bytes: 32 * 1024 * 1024,
            max_pids: 32,
            max_programs: 64,
            max_section_bytes: MAX_SECTION_BYTES,
            max_held_bytes: 64 * 1024 * 1024,
            max_scrambled_run: 32,
        }
    }
}

/// What the sections and the bytes waiting for a decision may hold, apart from
/// the PES: a section in progress on each PSI PID, and the bytes kept to find
/// the packets' alignment.
const CARRY_ALLOWANCE: usize = 2048;

impl Limits {
    /// The limits with every value in its range.
    pub(crate) fn clamped(mut self) -> Self {
        self.max_section_bytes = self.max_section_bytes.clamp(12, MAX_SECTION_BYTES);
        self.max_programs = self.max_programs.clamp(1, 256);
        self.max_pids = self.max_pids.clamp(1, 256);
        self.max_pes_bytes = self.max_pes_bytes.max(16);
        self.max_scrambled_run = self.max_scrambled_run.max(1);
        self.max_held_bytes = self.max_held_bytes.max(self.sections_allowance() + 4096);
        self
    }

    fn sections_allowance(&self) -> usize {
        (self.max_programs + 1) * self.max_section_bytes + CARRY_ALLOWANCE
    }

    /// What the PES may hold in all.
    pub(crate) fn pes_budget(&self) -> usize {
        self.max_held_bytes.saturating_sub(self.sections_allowance())
    }
}

/// Which program the demuxer follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Selection {
    /// The first the PAT lists (program 0, the network, is never one).
    #[default]
    First,
    /// The program with this number.
    Number(u16),
}

/// A PES packet put back together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PesPacket {
    /// The PID it came on.
    pub pid: u16,
    /// Its `stream_id`.
    pub stream_id: u8,
    /// Its presentation time on the 90 kHz clock, 33 bits as written (no
    /// wrap is undone here).
    pub pts: Option<u64>,
    /// Its decode time, when written, in the same terms.
    pub dts: Option<u64>,
    /// The program clock reference its first packet carried, on the 27 MHz clock.
    pub pcr: Option<u64>,
    /// `random_access_indicator` of its first packet.
    pub random_access: bool,
    /// What follows its header: the elementary stream's bytes.
    pub data: Bytes,
}

/// Why a program is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A followed stream's packets are scrambled: the demuxer cannot read them.
    Scrambled,
}

impl Refusal {
    /// The reason in a word.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scrambled => "scrambled",
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a call of the demuxer says, in the order it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DemuxEvent {
    /// The followed program's streams: when its PMT is first read, when the
    /// PMT changes (a new version, or other contents), and when the followed
    /// program changes.
    Streams(ProgramInfo),
    /// A PES.
    Pes(PesPacket),
    /// A program clock reference on the followed program's clock PID, 27 MHz.
    Pcr {
        /// The PID.
        pid: u16,
        /// The reference.
        value: u64,
    },
    /// Packets of a followed stream are missing or the sender says the clock
    /// jumped: the PES in progress on it was dropped, and what follows may
    /// need a keyframe.
    Discontinuity {
        /// The PID.
        pid: u16,
        /// The sender said so (`discontinuity_indicator`), against the
        /// counters showing a loss.
        announced: bool,
    },
    /// The followed program cannot be read, and nothing of it is given until
    /// another program is selected or its PMT changes.
    Refused {
        /// The program.
        program: u16,
        /// Why.
        reason: Refusal,
    },
}

/// What the demuxer has seen and dropped, since it was made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Packets read.
    pub packets: u64,
    /// Bytes skipped to find the alignment (or left at the end of the input).
    pub skipped_bytes: u64,
    /// Times the alignment was lost after it had been found.
    pub sync_losses: u64,
    /// Packets that could not be read (an adaptation field past the packet, the reserved control).
    pub bad_packets: u64,
    /// Packets with `transport_error_indicator`, dropped.
    pub tei_packets: u64,
    /// Null packets.
    pub null_packets: u64,
    /// Packets of a PID nothing followed asks for.
    pub ignored_packets: u64,
    /// Scrambled packets, dropped.
    pub scrambled_packets: u64,
    /// Packets of a refused program, dropped.
    pub refused_packets: u64,
    /// Duplicate packets (the standard's one repeat), dropped.
    pub duplicates: u64,
    /// Continuity counter breaks.
    pub discontinuities: u64,
    /// Sections whose CRC failed.
    pub crc_errors: u64,
    /// Sections with a bad header, a pointer past the packet, or lost halfway.
    pub bad_sections: u64,
    /// Sections over `max_section_bytes`.
    pub oversize_sections: u64,
    /// Sections read and kept.
    pub sections: u64,
    /// Sections not current, or of a table or program not wanted.
    pub ignored_sections: u64,
    /// PAT entries over `max_programs`.
    pub programs_dropped: u64,
    /// PMT streams over `max_pids`.
    pub streams_dropped: u64,
    /// Payload before the first start of a PES, dropped.
    pub orphan_packets: u64,
    /// PES whose header was not one, dropped.
    pub bad_pes: u64,
    /// PES with timestamps whose marker bits were wrong (delivered without them).
    pub bad_timestamps: u64,
    /// PES that ended before their declared length, dropped.
    pub truncated_pes: u64,
    /// PES over `max_pes_bytes`, dropped.
    pub oversize_pes: u64,
    /// PES dropped for `max_held_bytes`.
    pub held_drops: u64,
    /// PES in progress dropped for a loss of alignment or a lost packet.
    pub lost_pes: u64,
    /// PES delivered.
    pub pes: u64,
}
