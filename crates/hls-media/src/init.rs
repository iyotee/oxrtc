//! An init segment (`ftyp` and `moov`, ISO/IEC 14496-12) read into the tracks
//! it describes: from the `trak` boxes the track id, handler, timescale,
//! language, edit and sample entry; from `mvex` the sample defaults the
//! fragments fall back on; from `pssh` the protection systems it names.

use crate::atoms::{Cur, atoms, find};
use crate::entry::{self, Entry};
use crate::protection::Protection;
use crate::{InitError, MAX_INIT_BYTES, MAX_TRACKS};

/// Most `pssh` system ids kept, and most compatible brands.
const MAX_LISTED: usize = 32;
/// Most `elst` entries read.
const MAX_EDITS: u32 = 64;

/// A track's edit list, reduced to the two numbers that matter to a live
/// reader: how long the track starts empty and where in the media it starts.
/// [`FragmentReader`](crate::FragmentReader) gives the container's own times
/// (`tfdt`); [`SegmentReader`](crate::SegmentReader) applies these two to them,
/// as FFmpeg does, because FFmpeg's fMP4 writer says a late track here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Edit {
    /// Total duration of the leading empty edits, in the movie's timescale.
    pub empty: u64,
    /// `media_time` of the first edit that has media, in the track's timescale.
    pub media_time: i64,
}

/// One `trex`: the defaults of a track's samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trex {
    /// The track the defaults are for.
    pub track_id: u32,
    /// `default_sample_description_index`.
    pub description_index: u32,
    /// `default_sample_duration`.
    pub duration: u32,
    /// `default_sample_size`.
    pub size: u32,
    /// `default_sample_flags`.
    pub flags: u32,
}

/// One `trak`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitTrack {
    /// `tkhd`'s track id: what `tfhd` of each fragment names.
    pub id: u32,
    /// `hdlr`: `vide`, `soun`, `subt`...
    pub handler: [u8; 4],
    /// `mdhd`'s timescale: the unit of `tfdt` and of sample durations.
    pub timescale: u32,
    /// `mdhd`'s duration (0 in an init segment of a live stream).
    pub duration: u64,
    /// `mdhd`'s language: three lowercase letters, `und` when unset.
    pub language: [u8; 3],
    /// The edit list, when there is one.
    pub edit: Option<Edit>,
    /// The first sample entry.
    pub entry: Entry,
    /// What an encrypted entry says about its encryption.
    pub protection: Option<Protection>,
}

/// An init segment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Init {
    /// `ftyp`'s major brand (all zero when the segment has no `ftyp`).
    pub major: [u8; 4],
    /// `ftyp`'s compatible brands.
    pub compatible: Vec<[u8; 4]>,
    /// `mvhd`'s timescale.
    pub timescale: u32,
    /// `mvhd`'s duration.
    pub duration: u64,
    /// The tracks, in `moov` order, at most [`MAX_TRACKS`].
    pub tracks: Vec<InitTrack>,
    /// `mvex`'s defaults, one per track that has them.
    pub trex: Vec<Trex>,
    /// The system ids of the `pssh` boxes (Widevine, PlayReady, FairPlay,
    /// Clear Key...), in order.
    pub pssh: Vec<[u8; 16]>,
}

fn mvhd(body: &[u8]) -> Result<(u32, u64), InitError> {
    let mut cur = Cur::new(body, "mvhd");
    let (version, _) = cur.full()?;
    cur.skip(if version == 1 { 16 } else { 8 })?;
    let timescale = cur.u32()?;
    let duration = if version == 1 { cur.u64()? } else { u64::from(cur.u32()?) };
    Ok((timescale, duration))
}

fn mdhd(body: &[u8]) -> Result<(u32, u64, [u8; 3]), InitError> {
    let mut cur = Cur::new(body, "mdhd");
    let (version, _) = cur.full()?;
    cur.skip(if version == 1 { 16 } else { 8 })?;
    let timescale = cur.u32()?;
    let duration = if version == 1 { cur.u64()? } else { u64::from(cur.u32()?) };
    let packed = cur.u16()?;
    let letter = |shift: u16| u8::try_from(((packed >> shift) & 0x1F) + 0x60).unwrap_or(b'?');
    let language = [letter(10), letter(5), letter(0)];
    Ok((timescale, duration, if language.iter().all(u8::is_ascii_lowercase) { language } else { *b"und" }))
}

fn tkhd(body: &[u8]) -> Result<u32, InitError> {
    let mut cur = Cur::new(body, "tkhd");
    let (version, _) = cur.full()?;
    cur.skip(if version == 1 { 16 } else { 8 })?;
    cur.u32()
}

fn hdlr(body: &[u8]) -> Result<[u8; 4], InitError> {
    let mut cur = Cur::new(body, "hdlr");
    cur.full()?;
    cur.skip(4)?;
    cur.fourcc()
}

fn elst(body: &[u8]) -> Result<Edit, InitError> {
    let mut cur = Cur::new(body, "elst");
    let (version, _) = cur.full()?;
    let mut edit = Edit::default();
    let mut leading = true;
    for _ in 0..cur.u32()?.min(MAX_EDITS) {
        let (duration, media_time) =
            if version == 1 { (cur.u64()?, cur.i64()?) } else { (u64::from(cur.u32()?), i64::from(cur.i32()?)) };
        cur.skip(4)?; // media_rate
        if media_time < 0 {
            if leading {
                edit.empty = edit.empty.saturating_add(duration);
            }
        } else {
            edit.media_time = media_time;
            break;
        }
        leading = leading && media_time < 0;
    }
    Ok(edit)
}

fn trex(body: &[u8]) -> Result<Trex, InitError> {
    let mut cur = Cur::new(body, "trex");
    cur.full()?;
    Ok(Trex {
        track_id: cur.u32()?,
        description_index: cur.u32()?,
        duration: cur.u32()?,
        size: cur.u32()?,
        flags: cur.u32()?,
    })
}

fn trak(body: &[u8]) -> Result<Option<InitTrack>, InitError> {
    let tkhd_box = find(body, b"tkhd", "trak")?.ok_or(InitError::Bad("trak without tkhd"))?;
    let mdia = find(body, b"mdia", "trak")?.ok_or(InitError::Bad("trak without mdia"))?;
    let mdhd_box = find(mdia.body, b"mdhd", "mdia")?.ok_or(InitError::Bad("mdia without mdhd"))?;
    let hdlr_box = find(mdia.body, b"hdlr", "mdia")?.ok_or(InitError::Bad("mdia without hdlr"))?;
    let (timescale, duration, language) = mdhd(mdhd_box.body)?;
    let handler = hdlr(hdlr_box.body)?;
    let mut stsd = None;
    if let Some(minf) = find(mdia.body, b"minf", "mdia")?
        && let Some(stbl) = find(minf.body, b"stbl", "minf")?
    {
        stsd = find(stbl.body, b"stsd", "stbl")?;
    }
    let Some(stsd) = stsd else { return Ok(None) };
    let mut cur = Cur::new(stsd.body, "stsd");
    cur.full()?;
    cur.skip(4)?; // entry_count
    let Some(first) = atoms(cur.rest(), "stsd").next().transpose()? else { return Ok(None) };
    let (entry, protection) = entry::parse(handler, first);
    let mut edit = None;
    if let Some(edts) = find(body, b"edts", "trak")?
        && let Some(list) = find(edts.body, b"elst", "edts")?
    {
        edit = Some(elst(list.body)?);
    }
    Ok(Some(InitTrack { id: tkhd(tkhd_box.body)?, handler, timescale, duration, language, edit, entry, protection }))
}

fn moov(body: &[u8], init: &mut Init) -> Result<(), InitError> {
    for atom in atoms(body, "moov") {
        let atom = atom?;
        match &atom.kind {
            b"mvhd" => (init.timescale, init.duration) = mvhd(atom.body)?,
            b"trak" => {
                if let Some(track) = trak(atom.body)? {
                    if init.tracks.len() == MAX_TRACKS {
                        return Err(InitError::TooManyTracks);
                    }
                    init.tracks.push(track);
                }
            }
            b"mvex" => {
                for child in atoms(atom.body, "mvex") {
                    let child = child?;
                    if &child.kind == b"trex" && init.trex.len() < MAX_TRACKS {
                        init.trex.push(trex(child.body)?);
                    }
                }
            }
            b"pssh" if init.pssh.len() < MAX_LISTED => {
                let mut cur = Cur::new(atom.body, "pssh");
                cur.full()?;
                init.pssh.push(cur.take(16)?.try_into().map_err(|_| InitError::Short("pssh"))?);
            }
            _ => {}
        }
    }
    Ok(())
}

impl Init {
    /// Reads an init segment: `ftyp` (optional) and `moov`. Boxes after `moov`
    /// (an `sidx`, the first fragment of a segment that starts with its init)
    /// are not read.
    pub fn parse(data: &[u8]) -> Result<Self, InitError> {
        if data.len() > MAX_INIT_BYTES {
            return Err(InitError::TooLarge { len: data.len(), max: MAX_INIT_BYTES });
        }
        let mut init = Init::default();
        let mut seen = false;
        for atom in atoms(data, "init segment") {
            let atom = atom?;
            match &atom.kind {
                b"ftyp" | b"styp" => {
                    let mut cur = Cur::new(atom.body, "ftyp");
                    init.major = cur.fourcc()?;
                    cur.skip(4)?;
                    while cur.left() >= 4 && init.compatible.len() < MAX_LISTED {
                        init.compatible.push(cur.fourcc()?);
                    }
                }
                b"moov" => {
                    moov(atom.body, &mut init)?;
                    seen = true;
                    break;
                }
                _ => {}
            }
        }
        if !seen {
            return Err(InitError::NoMoov);
        }
        if init.tracks.is_empty() {
            return Err(InitError::NoTracks);
        }
        Ok(init)
    }
}
