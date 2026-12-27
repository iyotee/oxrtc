//! ADTS in the sniffer: a frame is told by the next frame's header being
//! where its length says, three headers in a row that agree.

use crate::format::Format;
use crate::sniff::Rule;

/// What an ADTS header says that all of a stream's headers share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shared {
    /// The ID bit: MPEG-4 or MPEG-2.
    pub id: u8,
    /// The profile (audio object type less one).
    pub profile: u8,
    /// `sampling_frequency_index`.
    pub sfi: u8,
    /// `channel_configuration`.
    pub channels: u8,
}

/// A parsed fixed and variable header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    /// What the stream's headers share.
    pub shared: Shared,
    /// The frame, header included, in bytes.
    pub frame: usize,
    /// The header's own length: 7, or 9 with a CRC.
    pub header: usize,
    /// `number_of_raw_data_blocks_in_frame`: one less than the blocks a frame holds.
    pub blocks: u8,
}

pub(crate) enum Parse {
    Ok(Header),
    Bad,
    Short,
}

/// The header at `at`: a syncword, layer 0, a sampling frequency index of the
/// table, a frame that holds its header.
pub(crate) fn header(data: &[u8], at: usize) -> Parse {
    let Some(bytes) = data.get(at..).and_then(|rest| rest.get(..7)) else {
        // Even the first bytes already say no when they are wrong.
        let seen = data.get(at..).unwrap_or_default();
        let sync = seen.first().is_none_or(|b| *b == 0xff) && seen.get(1).is_none_or(|b| b & 0xf6 == 0xf0);
        return if sync { Parse::Short } else { Parse::Bad };
    };
    let Ok(&[b0, b1, b2, b3, b4, b5, b6]) = <&[u8; 7]>::try_from(bytes) else { return Parse::Bad };
    if b0 != 0xff || b1 & 0xf6 != 0xf0 {
        return Parse::Bad;
    }
    let sfi = (b2 >> 2) & 0x0f;
    if sfi > 12 {
        return Parse::Bad;
    }
    let frame = (usize::from(b3 & 3) << 11) | (usize::from(b4) << 3) | usize::from(b5 >> 5);
    let header = if b1 & 1 == 1 { 7 } else { 9 };
    if frame < header {
        return Parse::Bad;
    }
    let shared = Shared { id: b1 & 0x08, profile: b2 >> 6, sfi, channels: ((b2 & 1) << 2) | (b3 >> 6) };
    Parse::Ok(Header { shared, frame, header, blocks: b6 & 3 })
}

/// Three headers in a row, each where the one before says, sharing their
/// fixed fields. At the end of the input a file of one whole frame, or of two,
/// is ADTS too.
pub(crate) fn adts(data: &[u8], end: bool) -> Rule {
    let mut at = 0;
    let mut first: Option<Shared> = None;
    for seen in 0..3 {
        if end && at == data.len() && seen >= 1 {
            return Rule::Yes(Format::Adts, 0);
        }
        match header(data, at) {
            Parse::Bad => return Rule::Refuse,
            Parse::Short if end => return Rule::Refuse,
            Parse::Short => return Rule::Need(at + 7),
            Parse::Ok(h) => {
                if first.is_some_and(|f| f != h.shared) {
                    return Rule::Refuse;
                }
                first = Some(h.shared);
                at += h.frame;
            }
        }
    }
    Rule::Yes(Format::Adts, 0)
}
