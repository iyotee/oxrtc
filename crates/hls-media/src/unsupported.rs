//! The sample entries oxrtc recognises and does not carry, and the reason it
//! gives for each: one table, so that a track nobody can play is named and
//! the tracks beside it are still delivered.

use crate::InitError;

/// Why an entry is not carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A codec oxrtc knows by name and does not take from HLS yet.
    Codec(&'static str),
    /// A sample entry no table names.
    Unknown,
    /// An entry of a codec oxrtc takes whose configuration cannot be read.
    Malformed(InitError),
}

/// A track oxrtc does not carry: its sample entry's type and the reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsupported {
    /// The sample entry's four-character type (the original format of an
    /// encrypted one).
    pub fourcc: [u8; 4],
    /// Why.
    pub why: Why,
}

impl Unsupported {
    /// The entry's type as text, with anything unprintable replaced.
    pub fn name(&self) -> String {
        self.fourcc.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { char::from(b) } else { '?' }).collect()
    }
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.name();
        match self.why {
            Why::Codec(codec) => write!(f, "{codec} ({name}) is not carried"),
            Why::Unknown => write!(f, "sample entry {name} is not known"),
            Why::Malformed(why) => write!(f, "{name} entry unreadable: {why}"),
        }
    }
}

/// The name of a codec oxrtc recognises by its sample entry type and does not
/// take from HLS.
pub fn recognised(fourcc: &[u8; 4]) -> Option<&'static str> {
    Some(match fourcc {
        b"av01" => "AV1",
        b"vp09" => "VP9",
        b"vp08" => "VP8",
        b"ac-3" => "AC-3",
        b"ec-3" => "E-AC-3",
        b"ac-4" => "AC-4",
        b"mp4v" => "MPEG-4 Part 2 video",
        b".mp3" | b"mp3 " => "MP3",
        b"dvh1" | b"dvhe" | b"dav1" => "Dolby Vision",
        b"jpeg" | b"mjpa" | b"mjpb" => "Motion JPEG",
        b"mhm1" | b"mhm2" => "MPEG-H audio",
        b"alac" => "ALAC",
        b"sowt" | b"twos" | b"ipcm" | b"fpcm" | b"in24" | b"in32" | b"lpcm" => "PCM",
        b"wvtt" | b"stpp" | b"tx3g" | b"c608" | b"c708" => "subtitles",
        _ => return None,
    })
}

/// The `Unsupported` of an entry of this type.
pub fn of(fourcc: [u8; 4]) -> Unsupported {
    Unsupported { fourcc, why: recognised(&fourcc).map_or(Why::Unknown, Why::Codec) }
}
