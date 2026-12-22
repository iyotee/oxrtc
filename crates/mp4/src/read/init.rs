//! The init segment of a recording: `ftyp` and `moov`.

use oxrtc_core::TrackInfo;
use oxrtc_recstore::Mtxi;

use super::cursor::{BoxRef, Cur, children, find, parse_box};
use super::entry::SampleEntry;
use super::{MAX_INIT_BYTES, ReadAt, ReadError};
use crate::MAX_TRACKS;

/// Boxes looked at before the `moov`: a file that has not got it by then is
/// not a recording.
const MAX_BOXES_BEFORE_MOOV: usize = 16;

/// A track's defaults for the samples of its fragments (`trex`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Trex {
    /// Default sample duration, in the track's timescale.
    pub duration: u32,
    /// Default sample size.
    pub size: u32,
    /// Default sample flags.
    pub flags: u32,
}

/// One track of the init segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitTrack {
    /// `tkhd`'s track ID.
    pub id: u32,
    /// `hdlr`'s handler type: `vide`, `soun`...
    pub handler: [u8; 4],
    /// `mdhd`'s timescale: the unit of the track's decode times.
    pub timescale: u32,
    /// The first sample entry of `stsd`.
    pub entry: SampleEntry,
    /// The defaults of `mvex`/`trex` for this track.
    pub trex: Trex,
}

impl InitTrack {
    /// The core's track for this one, its clock the track's timescale, or
    /// [`ReadError::UnsupportedEntry`] naming the entry the reader does not
    /// convert (`mp4v`, `ipcm`): the other tracks of the file stay readable.
    pub fn track_info(&self) -> Result<TrackInfo, ReadError> {
        self.entry.track_info(self.timescale)
    }

    /// Whether the track is a picture.
    pub fn is_video(&self) -> bool {
        &self.handler == b"vide"
    }

    /// Whether the track is a sound.
    pub fn is_audio(&self) -> bool {
        &self.handler == b"soun"
    }
}

/// An init segment, as the file says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Init {
    /// `ftyp`'s major brand.
    pub major_brand: [u8; 4],
    /// `mvhd`'s timescale (1000 in what MediaMTX and oxrtc write).
    pub timescale: u32,
    /// `mvhd`'s duration in its timescale: 0 when the recorder did not patch it.
    pub duration: u64,
    /// The tracks, in `moov` order.
    pub tracks: Vec<InitTrack>,
    /// Whether `moov` has an `mvex`: whether the file is fragmented.
    pub fragmented: bool,
    /// `moov/udta/mtxi`, absent from a file another program wrote.
    pub mtxi: Option<Mtxi>,
    /// Where the init segment ends in the file, the offset the first part
    /// starts at.
    pub header_len: u64,
}

impl Init {
    /// Reads `ftyp` and `moov` from the start of a file. `data` may be longer
    /// (the whole file): what follows `moov` is not looked at.
    pub fn parse(data: &[u8]) -> Result<Self, ReadError> {
        let mut major_brand = None;
        let mut moov = None;
        for found in children(data, 0).take(MAX_BOXES_BEFORE_MOOV) {
            let found = match found {
                Ok(found) => found,
                Err(error) if major_brand.is_some() => return Err(error),
                Err(_) => return Err(ReadError::NotInit("a box header that does not read")),
            };
            match &found.kind {
                b"ftyp" => major_brand = Some(found.body.first_chunk::<4>().copied().ok_or_else(ReadError::short)?),
                b"moov" => {
                    moov = Some(found);
                    break;
                }
                b"moof" | b"mdat" => return Err(ReadError::NotInit("a part before the moov")),
                _ => {}
            }
        }
        let major_brand = major_brand.ok_or(ReadError::NotInit("no ftyp"))?;
        let moov = moov.ok_or(ReadError::NotInit("no moov"))?;
        if moov.end > MAX_INIT_BYTES {
            return Err(ReadError::TooLarge { what: "ftyp and moov", limit: MAX_INIT_BYTES as u64 });
        }
        Self::from_moov(major_brand, &moov)
    }

    /// Reads the init segment at the start of `src`: only the boxes up to the
    /// end of `moov` are read.
    pub fn read<R: ReadAt + ?Sized>(src: &R) -> Result<Self, ReadError> {
        let total = src.size()?;
        let mut at = 0u64;
        for _ in 0..MAX_BOXES_BEFORE_MOOV {
            let mut head = [0u8; 16];
            let n = src.read_at(at, &mut head)?;
            let mut c = Cur::new(head.get(..n).unwrap_or_default());
            let (Ok(size), Ok(kind)) = (c.u32(), c.fourcc()) else { break };
            let size = match size {
                0 => total.saturating_sub(at),
                1 => c.u64().map_err(|_| ReadError::NotInit("a box header that does not read"))?,
                n => u64::from(n),
            };
            if size < 8 {
                return Err(ReadError::NotInit("a box header that does not read"));
            }
            let end = at.saturating_add(size);
            if &kind == b"moov" {
                if end > MAX_INIT_BYTES as u64 {
                    return Err(ReadError::TooLarge { what: "ftyp and moov", limit: MAX_INIT_BYTES as u64 });
                }
                let len = usize::try_from(end).map_err(|_| ReadError::NotInit("a moov past the address space"))?;
                let mut buf = vec![0u8; len];
                src.read_exact_at(0, &mut buf)?;
                return Self::parse(&buf);
            }
            if matches!(&kind, b"moof" | b"mdat") || end > total {
                break;
            }
            at = end;
        }
        Err(ReadError::NotInit("no moov"))
    }

    /// The track with this ID.
    pub fn track(&self, id: u32) -> Option<&InitTrack> {
        self.tracks.iter().find(|t| t.id == id)
    }

    fn from_moov(major_brand: [u8; 4], moov: &BoxRef<'_>) -> Result<Self, ReadError> {
        let base = inside(moov);
        let mvhd = find(moov.body, base, b"mvhd").ok_or(ReadError::NotInit("no mvhd"))?;
        let (timescale, duration) = mvhd_fields(mvhd.body)?;
        let mut tracks = Vec::new();
        let mut trex: Vec<(u32, Trex)> = Vec::new();
        let (mut fragmented, mut mtxi) = (false, None);
        for child in children(moov.body, base) {
            let child = child?;
            let inner = inside(&child);
            match &child.kind {
                b"trak" => {
                    if tracks.len() >= MAX_TRACKS {
                        return Err(ReadError::TooLarge { what: "tracks", limit: MAX_TRACKS as u64 });
                    }
                    tracks.push(read_track(child.body, inner)?);
                }
                b"mvex" => {
                    fragmented = true;
                    for t in children(child.body, inner) {
                        let t = t?;
                        if &t.kind == b"trex" {
                            trex.push(read_trex(t.body)?);
                        }
                    }
                }
                b"udta" => {
                    mtxi = find(child.body, inner, b"mtxi").and_then(|b| Mtxi::parse_body(b.body));
                }
                _ => {}
            }
        }
        for track in &mut tracks {
            track.trex = trex.iter().find(|(id, _)| *id == track.id).map(|(_, t)| *t).unwrap_or_default();
        }
        Ok(Self { major_brand, timescale, duration, tracks, fragmented, mtxi, header_len: moov.end as u64 })
    }
}

/// `mvhd`'s timescale and duration, of version 0 or 1.
fn mvhd_fields(body: &[u8]) -> Result<(u32, u64), ReadError> {
    let mut c = Cur::new(body);
    let (version, _) = c.version_flags()?;
    match version {
        0 => {
            c.skip(8)?;
            Ok((c.u32()?, u64::from(c.u32()?)))
        }
        1 => {
            c.skip(16)?;
            Ok((c.u32()?, c.u64()?))
        }
        _ => Err(ReadError::invalid("mvhd", "a version other than 0 and 1")),
    }
}

fn read_trex(body: &[u8]) -> Result<(u32, Trex), ReadError> {
    let mut c = Cur::new(body);
    c.skip(4)?;
    let id = c.u32()?;
    c.skip(4)?; // default_sample_description_index
    Ok((id, Trex { duration: c.u32()?, size: c.u32()?, flags: c.u32()? }))
}

/// The first child of type `kind`, or the error of a `trak` that lacks it.
fn need<'a>(data: &'a [u8], base: usize, kind: &[u8; 4]) -> Result<BoxRef<'a>, ReadError> {
    find(data, base, kind).ok_or(ReadError::invalid("trak", "a box it needs is missing"))
}

/// The offset a box's body starts at.
fn inside(b: &BoxRef<'_>) -> usize {
    b.end.saturating_sub(b.body.len())
}

fn read_track(body: &[u8], base: usize) -> Result<InitTrack, ReadError> {
    let tkhd = need(body, base, b"tkhd")?;
    let mut c = Cur::new(tkhd.body);
    let (version, _) = c.version_flags()?;
    c.skip(if version == 1 { 16 } else { 8 })?;
    let id = c.u32()?;
    let mdia = need(body, base, b"mdia")?;
    let mdhd = need(mdia.body, inside(&mdia), b"mdhd")?;
    let mut c = Cur::new(mdhd.body);
    let (version, _) = c.version_flags()?;
    c.skip(if version == 1 { 16 } else { 8 })?;
    let timescale = c.u32()?;
    let hdlr = need(mdia.body, inside(&mdia), b"hdlr")?;
    let mut c = Cur::new(hdlr.body);
    c.skip(8)?; // version, flags, pre_defined
    let handler = c.fourcc()?;
    let minf = need(mdia.body, inside(&mdia), b"minf")?;
    let stbl = need(minf.body, inside(&minf), b"stbl")?;
    let stsd = need(stbl.body, inside(&stbl), b"stsd")?;
    let mut c = Cur::new(stsd.body);
    c.skip(4)?;
    if c.u32()? == 0 {
        return Err(ReadError::invalid("stsd", "no sample entry"));
    }
    let entries = c.remainder();
    let first = parse_box(entries, 0)?;
    let entry = SampleEntry::parse(entries.get(..first.end).unwrap_or_default(), &handler)?;
    Ok(InitTrack { id, handler, timescale, entry, trex: Trex::default() })
}
