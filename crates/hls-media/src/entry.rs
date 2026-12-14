//! A track's sample entry (`stsd`, ISO/IEC 14496-12 8.5.2): what codec its
//! samples are and how it is configured, read from the entry's own header and
//! the configuration box inside it.

use oxrtc_core::aac::AudioConfig;

use crate::atoms::{Atom, Cur, atoms};
use crate::audio_config::{self, Esds, FlacConfig, OTI_AAC, OpusConfig};
use crate::nal_config::{self, AvcConfig, HevcConfig};
use crate::protection::{Protection, parse_sinf};
use crate::unsupported::{self, Unsupported, Why};
use crate::{InitError, MAX_DEPTH};

/// Where an entry's own children start in the box tree: `moov`, `trak`,
/// `mdia`, `minf`, `stbl`, `stsd`, then the entry.
const ENTRY_DEPTH: usize = 7;

/// A sample entry oxrtc understands, or the reason it does not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// H.264: `avc1` (parameter sets in the box) or `avc3` (in band).
    Avc {
        /// The entry type as written (the original format of an encrypted one).
        fourcc: [u8; 4],
        /// Its `avcC`.
        config: AvcConfig,
        /// The picture width the entry declares.
        width: u16,
        /// The picture height the entry declares.
        height: u16,
    },
    /// H.265: `hvc1` or `hev1`.
    Hevc {
        /// The entry type as written.
        fourcc: [u8; 4],
        /// Its `hvcC`.
        config: HevcConfig,
        /// The picture width the entry declares.
        width: u16,
        /// The picture height the entry declares.
        height: u16,
    },
    /// AAC in `mp4a`.
    Aac {
        /// Its `esds` and the `AudioSpecificConfig` in it.
        esds: Esds,
        /// The channel count the entry declares (0 when it leaves it to the config).
        channels: u16,
        /// The sample rate the entry declares (0 when it leaves it to the config).
        sample_rate: u32,
    },
    /// Opus.
    Opus {
        /// Its `dOps`.
        config: OpusConfig,
    },
    /// FLAC.
    Flac {
        /// Its `dfLa`.
        config: FlacConfig,
    },
    /// Anything else, with the reason.
    Unsupported(Unsupported),
}

impl Entry {
    /// Whether the parameter sets travel in the samples rather than in the
    /// entry: `avc3` and `hev1`, or an entry whose box carries none.
    pub fn in_band(&self) -> bool {
        match self {
            Self::Avc { fourcc, config, .. } => fourcc == b"avc3" || config.sps.is_none() || config.pps.is_none(),
            Self::Hevc { fourcc, config, .. } => {
                fourcc == b"hev1" || config.vps.is_none() || config.sps.is_none() || config.pps.is_none()
            }
            _ => false,
        }
    }

    /// Bytes of each NAL's length prefix in the samples, for the video entries.
    pub fn length_size(&self) -> Option<u8> {
        match self {
            Self::Avc { config, .. } => Some(config.length_size),
            Self::Hevc { config, .. } => Some(config.length_size),
            _ => None,
        }
    }
}

/// The first box of `kind` in an entry's children, looking inside the
/// QuickTime `wave` boxes an `mp4a` may wrap its `esds` in.
fn config<'a>(children: &'a [u8], kind: &[u8; 4], depth: usize) -> Result<Option<&'a [u8]>, InitError> {
    if depth > MAX_DEPTH {
        return Err(InitError::TooDeep);
    }
    for atom in atoms(children, "sample entry") {
        let atom = atom?;
        if &atom.kind == kind {
            return Ok(Some(atom.body));
        }
        if &atom.kind == b"wave"
            && let Some(found) = config(atom.body, kind, depth + 1)?
        {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

fn need<'a>(children: &'a [u8], kind: &[u8; 4], why: &'static str) -> Result<&'a [u8], InitError> {
    config(children, kind, ENTRY_DEPTH + 1)?.ok_or(InitError::Bad(why))
}

struct Header<'a> {
    width: u16,
    height: u16,
    channels: u16,
    sample_rate: u32,
    children: &'a [u8],
}

fn header<'a>(visual: bool, body: &'a [u8]) -> Result<Header<'a>, InitError> {
    let mut cur = Cur::new(body, "sample entry");
    cur.skip(8)?; // reserved, data_reference_index
    let mut head = Header { width: 0, height: 0, channels: 0, sample_rate: 0, children: &[] };
    if visual {
        cur.skip(16)?;
        head.width = cur.u16()?;
        head.height = cur.u16()?;
        cur.skip(50)?;
    } else {
        let version = cur.u16()?;
        cur.skip(6)?;
        head.channels = cur.u16()?;
        cur.skip(6)?;
        let rate = cur.u32()?;
        match version {
            0 => head.sample_rate = rate >> 16,
            1 => {
                head.sample_rate = rate >> 16;
                cur.skip(16)?;
            }
            // QuickTime sound version 2: the rate and channels follow in
            // 64-bit fields; the codec's own configuration gives them.
            2 => {
                head.channels = 0;
                cur.skip(36)?;
            }
            _ => return Err(InitError::Bad("audio sample entry version over 2")),
        }
    }
    head.children = cur.rest();
    Ok(head)
}

fn avc(fourcc: [u8; 4], head: &Header<'_>) -> Result<Entry, InitError> {
    let body = need(head.children, b"avcC", "avc entry without avcC")?;
    Ok(Entry::Avc { fourcc, config: nal_config::parse_avcc(body)?, width: head.width, height: head.height })
}

fn hevc(fourcc: [u8; 4], head: &Header<'_>) -> Result<Entry, InitError> {
    let body = need(head.children, b"hvcC", "hevc entry without hvcC")?;
    Ok(Entry::Hevc { fourcc, config: nal_config::parse_hvcc(body)?, width: head.width, height: head.height })
}

fn mp4a(fourcc: [u8; 4], head: &Header<'_>) -> Result<Entry, InitError> {
    let esds = audio_config::parse_esds(need(head.children, b"esds", "mp4a entry without esds")?)?;
    match esds.object_type {
        OTI_AAC => {
            AudioConfig::parse(&esds.config).map_err(|_| InitError::Bad("AudioSpecificConfig unreadable"))?;
            Ok(Entry::Aac { esds, channels: head.channels, sample_rate: head.sample_rate })
        }
        0x69 | 0x6B => Ok(Entry::Unsupported(Unsupported { fourcc, why: Why::Codec("MP3") })),
        _ => Ok(Entry::Unsupported(Unsupported { fourcc, why: Why::Codec("MPEG-4 audio of another object type") })),
    }
}

fn opus(head: &Header<'_>) -> Result<Entry, InitError> {
    let opus = audio_config::parse_dops(need(head.children, b"dOps", "Opus entry without dOps")?)?;
    if opus.mapping_family != 0 || !(1..=2).contains(&opus.channels) {
        return Err(InitError::Bad("Opus with more than two channels or a channel mapping"));
    }
    Ok(Entry::Opus { config: opus })
}

fn flac(head: &Header<'_>) -> Result<Entry, InitError> {
    let flac = audio_config::parse_dfla(need(head.children, b"dfLa", "fLaC entry without dfLa")?)?;
    Ok(Entry::Flac { config: flac })
}

fn dispatch(visual: bool, fourcc: [u8; 4], body: &[u8]) -> Result<Entry, InitError> {
    let head = header(visual, body)?;
    match (&fourcc, visual) {
        (b"avc1" | b"avc3", true) => avc(fourcc, &head),
        (b"hvc1" | b"hev1", true) => hevc(fourcc, &head),
        (b"mp4a", false) => mp4a(fourcc, &head),
        (b"Opus", false) => opus(&head),
        (b"fLaC", false) => flac(&head),
        _ => Ok(Entry::Unsupported(unsupported::of(fourcc))),
    }
}

/// Reads a sample entry of a track whose handler is `handler`. A configuration
/// that cannot be read makes the entry [`Entry::Unsupported`], not an error:
/// the tracks beside it are still good.
pub(crate) fn parse(handler: [u8; 4], atom: Atom<'_>) -> (Entry, Option<Protection>) {
    let visual = &handler == b"vide";
    if !visual && &handler != b"soun" {
        return (Entry::Unsupported(unsupported::of(atom.kind)), None);
    }
    let mut fourcc = atom.kind;
    let mut protection = None;
    if matches!(&fourcc, b"encv" | b"enca") {
        let sinf =
            header(visual, atom.body).and_then(|head| need(head.children, b"sinf", "encrypted entry without sinf"));
        match sinf.and_then(parse_sinf) {
            Ok(found) => {
                fourcc = found.original_format;
                protection = Some(found);
            }
            Err(why) => return (Entry::Unsupported(Unsupported { fourcc, why: Why::Malformed(why) }), None),
        }
    }
    match dispatch(visual, fourcc, atom.body) {
        Ok(entry) => (entry, protection),
        Err(why) => (Entry::Unsupported(Unsupported { fourcc, why: Why::Malformed(why) }), protection),
    }
}
