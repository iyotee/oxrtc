//! One `moof` read into the places and times of its samples (ISO/IEC 14496-12,
//! 8.8): `tfhd` with every default and the two base-data-offset flags, `tfdt`
//! in both versions, `trun` in every flag combination, and the auxiliary
//! information of a protected track (`senc`, `saiz`, `saio`) kept raw.
//!
//! Nothing here reads the `mdat`: a sample is an offset and a size in the
//! segment, which [`crate::fragment`] checks against the bytes it has.

use bytes::Bytes;

use crate::atoms::{Cur, atoms};
use crate::{InitError, Trex};

/// Most samples a `moof` may describe.
pub const MAX_FRAGMENT_SAMPLES: usize = 4096;

const TFHD_BASE_OFFSET: u32 = 0x1;
const TFHD_DESCRIPTION: u32 = 0x2;
const TFHD_DURATION: u32 = 0x8;
const TFHD_SIZE: u32 = 0x10;
const TFHD_FLAGS: u32 = 0x20;
const TFHD_BASE_IS_MOOF: u32 = 0x2_0000;
const TRUN_OFFSET: u32 = 0x1;
const TRUN_FIRST_FLAGS: u32 = 0x4;
const TRUN_DURATION: u32 = 0x100;
const TRUN_SIZE: u32 = 0x200;
const TRUN_FLAGS: u32 = 0x400;
const TRUN_CTS: u32 = 0x800;

/// One sample of a track fragment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    /// Decode time in the track's timescale.
    pub dts: u64,
    /// Presentation time minus decode time, in the track's timescale.
    pub cts: i64,
    /// Duration in the track's timescale.
    pub duration: u32,
    /// Size in bytes.
    pub size: u32,
    /// The ISO sample flags (`sample_depends_on`, `sample_is_non_sync_sample`...).
    pub flags: u32,
    /// Offset of its first byte in the segment.
    pub offset: u64,
}

/// What a protected track fragment carries to decrypt its samples (ISO/IEC
/// 23001-7), kept as the boxes' bodies for the decryption layer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Aux {
    /// `senc` body: per-sample IVs and subsample maps.
    pub senc: Option<Bytes>,
    /// `saiz` body: the size of each sample's auxiliary information.
    pub saiz: Option<Bytes>,
    /// `saio` body: where it is.
    pub saio: Option<Bytes>,
}

/// One `traf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Traf {
    /// The track the fragment is of.
    pub track_id: u32,
    /// Its samples, in decode order.
    pub samples: Vec<Sample>,
    /// Auxiliary information of an encrypted track.
    pub aux: Aux,
    /// Whether `tfdt` dated it (otherwise it continues the track's last end).
    pub dated: bool,
    /// Where the track's time is after the last sample.
    pub next_dts: u64,
    /// Where the data of its last run ends.
    pub data_end: u64,
}

/// A track of the init segment: its defaults and where its time is.
#[derive(Debug, Clone, Copy)]
pub struct Known {
    /// The track id.
    pub id: u32,
    /// `trex`, when the init has one.
    pub trex: Option<Trex>,
    /// Decode time after the track's last sample.
    pub next_dts: u64,
}

/// Why a `traf` gave no samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrafError {
    /// It names a track the init does not have.
    Unknown(u32),
    /// It does not read.
    Bad(&'static str),
}

impl From<InitError> for TrafError {
    fn from(error: InitError) -> Self {
        Self::Bad(match error {
            InitError::Short(what) | InitError::BoxSize(what) | InitError::Bad(what) => what,
            _ => "box layout",
        })
    }
}

#[derive(Default)]
struct Tfhd {
    track: u32,
    base_data_offset: Option<u64>,
    duration: Option<u32>,
    size: Option<u32>,
    flags: Option<u32>,
    base_is_moof: bool,
}

fn tfhd(body: &[u8]) -> Result<Tfhd, TrafError> {
    let mut cur = Cur::new(body, "tfhd");
    let (_, flags) = cur.full()?;
    let mut out = Tfhd { track: cur.u32()?, base_is_moof: flags & TFHD_BASE_IS_MOOF != 0, ..Tfhd::default() };
    if flags & TFHD_BASE_OFFSET != 0 {
        out.base_data_offset = Some(cur.u64()?);
    }
    if flags & TFHD_DESCRIPTION != 0 {
        cur.skip(4)?;
    }
    if flags & TFHD_DURATION != 0 {
        out.duration = Some(cur.u32()?);
    }
    if flags & TFHD_SIZE != 0 {
        out.size = Some(cur.u32()?);
    }
    if flags & TFHD_FLAGS != 0 {
        out.flags = Some(cur.u32()?);
    }
    Ok(out)
}

fn tfdt(body: &[u8]) -> Result<u64, TrafError> {
    let mut cur = Cur::new(body, "tfdt");
    let (version, _) = cur.full()?;
    Ok(if version == 1 { cur.u64()? } else { u64::from(cur.u32()?) })
}

/// The defaults a run falls back on, and the time and place it starts at.
struct Run<'a> {
    head: &'a Tfhd,
    trex: Option<Trex>,
    base: u64,
}

/// Where a `trun` leaves off: the next decode time and the next data offset.
struct Cursor {
    dts: u64,
    pos: u64,
}

fn trun(
    body: &[u8],
    run: &Run<'_>,
    at: &mut Cursor,
    budget: &mut usize,
    out: &mut Vec<Sample>,
) -> Result<(), TrafError> {
    let mut cur = Cur::new(body, "trun");
    let (_, flags) = cur.full()?;
    let count = usize::try_from(cur.u32()?).unwrap_or(usize::MAX);
    if count > *budget {
        return Err(TrafError::Bad("more samples than a fragment may hold"));
    }
    let data_offset = if flags & TRUN_OFFSET != 0 { Some(cur.i32()?) } else { None };
    let first_flags = if flags & TRUN_FIRST_FLAGS != 0 { Some(cur.u32()?) } else { None };
    let fields = [TRUN_DURATION, TRUN_SIZE, TRUN_FLAGS, TRUN_CTS].iter().filter(|f| flags & **f != 0).count();
    if count.saturating_mul(4 * fields) > cur.left() {
        return Err(TrafError::Bad("trun ends early"));
    }
    if let Some(offset) = data_offset {
        at.pos = run
            .base
            .checked_add_signed(i64::from(offset))
            .ok_or(TrafError::Bad("a data offset before the start of the segment"))?;
    }
    for index in 0..count {
        let duration = if flags & TRUN_DURATION != 0 { cur.u32()? } else { 0 };
        let size = if flags & TRUN_SIZE != 0 { cur.u32()? } else { 0 };
        let own_flags = if flags & TRUN_FLAGS != 0 { Some(cur.u32()?) } else { None };
        let raw_cts = if flags & TRUN_CTS != 0 { cur.u32()? } else { 0 };
        let duration = if flags & TRUN_DURATION != 0 {
            duration
        } else {
            run.head.duration.or(run.trex.map(|t| t.duration)).unwrap_or(0)
        };
        let size = if flags & TRUN_SIZE != 0 {
            size
        } else {
            run.head.size.or(run.trex.map(|t| t.size)).ok_or(TrafError::Bad("a sample with no size"))?
        };
        let flags_of = own_flags
            .or(if index == 0 { first_flags } else { None })
            .or(run.head.flags)
            .or(run.trex.map(|t| t.flags))
            .unwrap_or(0);
        // Version 0 says unsigned, version 1 signed. Writers that put a
        // negative offset in a version 0 box exist (FFmpeg reads both as
        // signed), and no real composition offset is over 2^31 ticks: both
        // versions are read as signed.
        let cts = i64::from(i32::from_be_bytes(raw_cts.to_be_bytes()));
        out.push(Sample { dts: at.dts, cts, duration, size, flags: flags_of, offset: at.pos });
        at.dts = at.dts.saturating_add(u64::from(duration));
        at.pos = at.pos.saturating_add(u64::from(size));
    }
    *budget -= count;
    Ok(())
}

fn traf(body: &[u8], moof_start: u64, prev_end: u64, known: &[Known], budget: &mut usize) -> Result<Traf, TrafError> {
    let mut head = None;
    let mut decode_time = None;
    let mut runs = Vec::new();
    let mut aux = Aux::default();
    for atom in atoms(body, "traf") {
        let atom = atom?;
        match &atom.kind {
            b"tfhd" => head = Some(tfhd(atom.body)?),
            b"tfdt" => decode_time = Some(tfdt(atom.body)?),
            b"trun" => runs.push(atom.body),
            b"senc" => aux.senc = Some(Bytes::copy_from_slice(atom.body)),
            b"saiz" => aux.saiz = Some(Bytes::copy_from_slice(atom.body)),
            b"saio" => aux.saio = Some(Bytes::copy_from_slice(atom.body)),
            _ => {}
        }
    }
    let head = head.ok_or(TrafError::Bad("traf without tfhd"))?;
    let track = known.iter().find(|k| k.id == head.track).ok_or(TrafError::Unknown(head.track))?;
    let base = match head.base_data_offset {
        Some(absolute) => absolute,
        None if head.base_is_moof => moof_start,
        None => prev_end,
    };
    let mut at = Cursor { dts: decode_time.unwrap_or(track.next_dts), pos: base };
    let run = Run { head: &head, trex: track.trex, base };
    let mut samples = Vec::new();
    for body in runs {
        trun(body, &run, &mut at, budget, &mut samples)?;
    }
    Ok(Traf { track_id: head.track, samples, aux, dated: decode_time.is_some(), next_dts: at.dts, data_end: at.pos })
}

/// Reads the `moof` whose body is `body` and which starts at `moof_start` in
/// the segment. One entry per `traf`, in order; a `traf` that does not read is
/// an `Err` beside the ones that do. The samples of the whole `moof` are
/// bounded by [`MAX_FRAGMENT_SAMPLES`].
pub fn parse_moof(body: &[u8], moof_start: u64, known: &[Known]) -> Vec<Result<Traf, TrafError>> {
    let mut out = Vec::new();
    let mut budget = MAX_FRAGMENT_SAMPLES;
    let mut prev_end = moof_start;
    for atom in atoms(body, "moof") {
        let Ok(atom) = atom else {
            out.push(Err(TrafError::Bad("a box of the moof does not fit")));
            break;
        };
        if &atom.kind != b"traf" {
            continue;
        }
        let item = traf(atom.body, moof_start, prev_end, known, &mut budget);
        if let Ok(parsed) = &item {
            prev_end = parsed.data_end;
        }
        out.push(item);
    }
    out
}
