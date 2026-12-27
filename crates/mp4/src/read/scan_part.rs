//! One `moof` read into the places of its samples (ISO/IEC 14496-12, 8.8):
//! `tfhd`, `tfdt` and `trun` with every combination of flags, the defaults of
//! `tfhd` and `trex`, and the three rules for where a run's data starts.

use super::cursor::{BoxRef, Cur, children};
use super::scan::SampleRef;
use super::{MAX_PART_SAMPLES, MAX_RUN_SAMPLES, Trex};

/// `sample_is_non_sync_sample`.
const NON_SYNC: u32 = 0x0001_0000;
/// `sample_depends_on` = 1: depends on other samples.
const DEPENDS_YES: u32 = 0x0100_0000;

/// Whether a sample with these flags can be started from.
pub(super) fn is_sync(flags: u32) -> bool {
    flags & (NON_SYNC | DEPENDS_YES) == 0
}

/// What `tfhd` says.
struct Tfhd {
    track: u32,
    base_data_offset: Option<u64>,
    default_duration: Option<u32>,
    default_size: Option<u32>,
    default_flags: Option<u32>,
    default_base_is_moof: bool,
}

fn tfhd(body: &[u8]) -> Result<Tfhd, &'static str> {
    let short = |_| "a tfhd that ends early";
    let mut c = Cur::new(body);
    let (_, flags) = c.version_flags().map_err(short)?;
    let track = c.u32().map_err(short)?;
    let mut out = Tfhd {
        track,
        base_data_offset: None,
        default_duration: None,
        default_size: None,
        default_flags: None,
        default_base_is_moof: flags & 0x02_0000 != 0,
    };
    if flags & 0x1 != 0 {
        out.base_data_offset = Some(c.u64().map_err(short)?);
    }
    if flags & 0x2 != 0 {
        c.skip(4).map_err(short)?;
    }
    if flags & 0x8 != 0 {
        out.default_duration = Some(c.u32().map_err(short)?);
    }
    if flags & 0x10 != 0 {
        out.default_size = Some(c.u32().map_err(short)?);
    }
    if flags & 0x20 != 0 {
        out.default_flags = Some(c.u32().map_err(short)?);
    }
    Ok(out)
}

fn tfdt(body: &[u8]) -> Result<u64, &'static str> {
    let short = |_| "a tfdt that ends early";
    let mut c = Cur::new(body);
    let (version, _) = c.version_flags().map_err(short)?;
    if version == 1 { c.u64().map_err(short) } else { c.u32().map(u64::from).map_err(short) }
}

/// Reads the `moof` `whole` (header included), which starts at `moof_start` in
/// the file, whose samples must lie in `payload` (the `mdat`'s data). Pushes
/// every sample on `out` (the caller keeps those of the tracks it knows); `clock` is each track's next
/// decode time, kept from part to part.
pub(super) fn read_part(
    whole: &[u8],
    moof_start: u64,
    payload: (u64, u64),
    known: &[(u32, Trex)],
    clock: &mut Vec<(u32, u64)>,
    out: &mut Vec<SampleRef>,
) -> Result<(), &'static str> {
    let moof = super::cursor::parse_box(whole, 0).map_err(|_| "a moof that does not read")?;
    let mut previous_end: Option<u64> = None;
    for traf in children(moof.body, 0) {
        let traf = traf.map_err(|_| "a moof with a box that does not read")?;
        if &traf.kind != b"traf" {
            continue;
        }
        let end = read_traf(&traf, moof_start, previous_end, payload, known, clock, out)?;
        previous_end = Some(end);
        if out.len() > MAX_PART_SAMPLES {
            return Err("a part with more samples than the reader walks");
        }
    }
    Ok(())
}

/// One `traf`; returns where its data ends.
fn read_traf(
    traf: &BoxRef<'_>,
    moof_start: u64,
    previous_end: Option<u64>,
    payload: (u64, u64),
    known: &[(u32, Trex)],
    clock: &mut Vec<(u32, u64)>,
    out: &mut Vec<SampleRef>,
) -> Result<u64, &'static str> {
    let (mut header, mut decode, mut runs) = (None, None, Vec::new());
    for child in children(traf.body, 0) {
        let child = child.map_err(|_| "a traf with a box that does not read")?;
        match &child.kind {
            b"tfhd" => header = Some(tfhd(child.body)?),
            b"tfdt" => decode = Some(tfdt(child.body)?),
            b"trun" => runs.push(child.body),
            _ => {}
        }
    }
    let header = header.ok_or("a traf with no tfhd")?;
    let trex = known.iter().find(|(id, _)| *id == header.track).map(|(_, t)| *t);
    let base = match (header.base_data_offset, header.default_base_is_moof, previous_end) {
        (Some(explicit), _, _) => explicit,
        (None, false, Some(end)) => end,
        _ => moof_start,
    };
    let trex_or_zero = trex.unwrap_or_default();
    let mut dts =
        decode.or_else(|| clock.iter().find(|(id, _)| *id == header.track).map(|(_, next)| *next)).unwrap_or(0);
    let mut cursor = base;
    for body in runs {
        let run = trun(body)?;
        let mut at = match run.data_offset {
            Some(delta) => base.checked_add_signed(i64::from(delta)).ok_or("a data offset before the file")?,
            None => cursor,
        };
        for (index, sample) in run.samples.iter().enumerate() {
            let duration = sample.duration.or(header.default_duration).unwrap_or(trex_or_zero.duration);
            let size = sample.size.or(header.default_size).unwrap_or(trex_or_zero.size);
            let flags = match (sample.flags, run.first_flags, index) {
                (Some(flags), _, _) => flags,
                (None, Some(first), 0) => first,
                _ => header.default_flags.unwrap_or(trex_or_zero.flags),
            };
            let end = at.checked_add(u64::from(size)).ok_or("a sample past the file")?;
            if at < payload.0 || end > payload.1 {
                return Err("a sample outside the mdat that follows its moof");
            }
            out.push(SampleRef {
                track: header.track,
                dts,
                cts_offset: sample.cts,
                duration,
                size,
                offset: at,
                sync: is_sync(flags),
            });
            dts = dts.checked_add(u64::from(duration)).ok_or("a decode time past 64 bits")?;
            at = end;
        }
        cursor = at;
        if out.len() > MAX_PART_SAMPLES {
            return Err("a part with more samples than the reader walks");
        }
    }
    if trex.is_some() {
        match clock.iter_mut().find(|(id, _)| *id == header.track) {
            Some(slot) => slot.1 = dts,
            None => clock.push((header.track, dts)),
        }
    }
    Ok(cursor)
}

/// What one sample of a `trun` says; a field the run does not carry is `None`.
struct RunSample {
    duration: Option<u32>,
    size: Option<u32>,
    flags: Option<u32>,
    cts: i64,
}

struct Trun {
    data_offset: Option<i32>,
    first_flags: Option<u32>,
    samples: Vec<RunSample>,
}

fn trun(body: &[u8]) -> Result<Trun, &'static str> {
    let short = |_| "a trun that ends early";
    let mut c = Cur::new(body);
    let (version, flags) = c.version_flags().map_err(short)?;
    let count = c.u32().map_err(short)?;
    if count > MAX_RUN_SAMPLES {
        return Err("a trun with more samples than the reader walks");
    }
    let data_offset = if flags & 0x1 != 0 { Some(c.i32().map_err(short)?) } else { None };
    let first_flags = if flags & 0x4 != 0 { Some(c.u32().map_err(short)?) } else { None };
    let mut samples = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let duration = if flags & 0x100 != 0 { Some(c.u32().map_err(short)?) } else { None };
        let size = if flags & 0x200 != 0 { Some(c.u32().map_err(short)?) } else { None };
        let sample_flags = if flags & 0x400 != 0 { Some(c.u32().map_err(short)?) } else { None };
        let cts = if flags & 0x800 != 0 {
            let raw = c.u32().map_err(short)?;
            // Version 0 is unsigned, version 1 signed (FFmpeg reads both so).
            if version == 0 { i64::from(raw) } else { i64::from(i32::from_be_bytes(raw.to_be_bytes())) }
        } else {
            0
        };
        samples.push(RunSample { duration, size, flags: sample_flags, cts });
    }
    Ok(Trun { data_offset, first_flags, samples })
}
