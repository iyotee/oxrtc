//! The video rules of the sniffer: Annex B (H.264 or H.265) and Motion JPEG
//! behind junk.

use crate::format::Format;
use crate::sniff::{MAX_SNIFF, Rule, first_marker};

/// How far into the stream an Annex B verdict looks for its NAL units, and a
/// JPEG its start of image (go2rtc: 256 bytes for the first, 4096 for the second).
pub const WINDOW: usize = 4096;
/// The NAL unit headers an Annex B verdict is taken from.
const HEADERS: usize = 3;
/// The zero bytes that may come before a start code.
const MAX_ZEROS: usize = 8;

fn h264_header(b0: u8) -> bool {
    if b0 & 0x80 != 0 {
        return false;
    }
    let reference = (b0 >> 5) & 3;
    match b0 & 0x1f {
        // A slice, a slice of the auxiliary picture: any reference.
        1 | 19 => true,
        // An IDR slice, a sequence or picture parameter set: a reference.
        5 | 7 | 8 => reference != 0,
        // SEI, delimiter, end of sequence, end of stream, filler: never one.
        6 | 9..=12 => reference == 0,
        _ => false,
    }
}

fn h265_header(b0: u8, b1: u8) -> bool {
    if b0 & 0x80 != 0 || b1 & 7 == 0 {
        return false;
    }
    // Only layer 0: a stream that carries more is not the base view's.
    if (b0 & 1) != 0 || (b1 >> 3) != 0 {
        return false;
    }
    matches!((b0 >> 1) & 0x3f, 0..=9 | 16..=21 | 32..=40)
}

/// What a NAL unit header names, as the two codecs read it.
fn pick(headers: &[[u8; 2]]) -> Option<Format> {
    let [first, ..] = headers else { return None };
    let t264 = first[0] & 0x1f;
    let t265 = (first[0] >> 1) & 0x3f;
    // A parameter set first is a start: what follows may be a unit an
    // extension of the codec added (an SVC prefix), and go2rtc asks no more.
    if first[0] & 0x80 == 0 && t264 == 7 {
        return Some(Format::H264);
    }
    if matches!(t265, 32 | 33) && h265_header(first[0], first[1]) {
        return Some(Format::H265);
    }
    let h264 = headers.iter().all(|h| h264_header(h[0]));
    let h265 = headers.iter().all(|h| h265_header(h[0], h[1]));
    // One unit alone says little; two or more that agree are a stream joined
    // anywhere.
    let enough = headers.len() >= 2;
    match (h264, h265) {
        (true, false) if enough => Some(Format::H264),
        (false, true) if enough => Some(Format::H265),
        (true, true) if t264 == 9 => Some(Format::H264),
        (true, true) if matches!(t265, 35 | 39 | 40) => Some(Format::H265),
        _ => None,
    }
}

/// `00 00 01` or `00 00 00 01` first, then a parameter set or NAL unit headers
/// that are one codec's: go2rtc needs exactly four bytes, and an SPS or a VPS as
/// the first unit, or it refuses the stream.
pub(crate) fn annexb(data: &[u8], end: bool) -> Rule {
    let zeros = data.iter().take(MAX_ZEROS + 1).take_while(|b| **b == 0).count();
    if zeros > MAX_ZEROS {
        return Rule::Refuse;
    }
    match data.get(zeros) {
        None if end => return Rule::Refuse,
        None => return Rule::Need(zeros + 1),
        Some(1) if zeros >= 2 => {}
        Some(_) => return Rule::No,
    }
    let region = data.get(..data.len().min(WINDOW)).unwrap_or_default();
    // Each start code's header, once its two bytes are there.
    let mut headers: Vec<[u8; 2]> = Vec::with_capacity(HEADERS);
    let mut from = zeros + 1;
    let mut complete = true;
    while headers.len() < HEADERS {
        match region.get(from..from + 2) {
            Some(&[a, b]) => headers.push([a, b]),
            // A last byte alone: an H.264 header is that byte (a second that no H.265 header has
            // stands in), where H.265's needs both.
            _ if end && let Some(&a) = region.get(from) => {
                headers.push([a, 0xff]);
                complete = false;
                break;
            }
            _ => {
                complete = false;
                break;
            }
        }
        if headers.len() == HEADERS {
            break;
        }
        let rest = region.get(from..).unwrap_or_default();
        match rest.windows(3).position(|w| w == [0, 0, 1]) {
            Some(at) => from += at + 3,
            None => {
                complete = false;
                break;
            }
        }
    }
    let decided = complete || data.len() >= WINDOW || end;
    if !decided {
        return Rule::Need((data.len() + 256).min(WINDOW));
    }
    match pick(&headers) {
        Some(format) => Rule::Yes(format, 0),
        None => Rule::Refuse,
    }
}

/// Where a start of image followed by a marker may begin: the first position
/// in `data` of FF D8 FF and a marker a picture opens with.
fn soi_at(data: &[u8], from: usize) -> Option<usize> {
    let tail = data.get(from..)?;
    tail.windows(4).position(|w| matches!(w, [0xff, 0xd8, 0xff, m] if first_marker(*m))).map(|at| at + from)
}

/// A picture behind junk (an HTTP head, a boundary line, a stray byte): a
/// start of image within the first 4096 bytes whose first marker segment ends
/// where the next marker begins. go2rtc takes the first FF D8 FF DB it finds.
pub(crate) fn junk_jpeg(data: &[u8], end: bool) -> Rule {
    if data.first() == Some(&0xff) {
        return Rule::No;
    }
    let region = data.get(..data.len().min(WINDOW + 3)).unwrap_or_default();
    let mut from = 1;
    while let Some(at) = soi_at(region, from) {
        if at > WINDOW - 4 {
            break;
        }
        // The marker's segment: its length counts itself, not the marker.
        let Some(&[hi, lo]) = data.get(at + 4..at + 6) else {
            return if end { Rule::No } else { Rule::Need(at + 6) };
        };
        let segment = usize::from(u16::from_be_bytes([hi, lo]));
        if segment >= 2 {
            let next = at + 4 + segment;
            if next + 2 > MAX_SNIFF {
                return Rule::Yes(Format::Mjpeg, at);
            }
            match data.get(next..next + 2) {
                Some(&[0xff, m]) if (0xc0..=0xfe).contains(&m) => return Rule::Yes(Format::Mjpeg, at),
                Some(_) => {}
                None if end => {}
                None => return Rule::Need(next + 2),
            }
        }
        from = at + 1;
    }
    if data.len() < WINDOW && !end { Rule::Need(WINDOW) } else { Rule::No }
}
