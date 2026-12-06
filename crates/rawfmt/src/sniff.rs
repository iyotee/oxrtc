//! The sniffer: which format a stream is, from its first bytes. Pure: bytes in,
//! a verdict out, no clock and no state, so a verdict can be tested at every
//! cut of a file and fuzzed.
//!
//! The rules are go2rtc's `pkg/magic/producer.go` made safer: each one
//! confirms before it decides. go2rtc takes any stream whose first byte is
//! the letter G for MPEG-TS (an HTTP error page, "GET"), reads FF F1 as ADTS
//! from two bytes, and says "unsupported header" with four bytes of the
//! payload. Here MPEG-TS needs its sync byte again one packet on, three times,
//! ADTS three headers that chain, Annex B three NAL unit headers that agree,
//! Motion JPEG after junk a segment that ends where the next marker begins.
//!
//! **A verdict never changes with more bytes**: once [`Sniff::Is`] or
//! [`Sniff::Not`], every longer input gives the same. Rules are tried in
//! order, each answering yes, no or "more bytes first"; the first yes or
//! "more" wins, so a later rule never answers where an earlier one may still.

use crate::format::Format;
use crate::identify::identify;
use crate::sniff_adts::adts;
use crate::sniff_video::{annexb, junk_jpeg};

/// The most bytes a verdict ever waits for.
pub const MAX_SNIFF: usize = 65_536;

/// What the first bytes say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniff {
    /// Not decided: the stream could still be several things. The number is
    /// the length the input needs to have for the verdict to move (more than
    /// it has, at most [`MAX_SNIFF`]).
    NeedMore(usize),
    /// This format, the reader to be given the input without its first `skip`
    /// bytes (junk in front of a Motion JPEG).
    Is(Format, usize),
    /// None this crate reads.
    Not,
}

/// One rule's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rule {
    Yes(Format, usize),
    No,
    /// The rule needs the input to be this long to answer.
    Need(usize),
    /// The input starts like this rule's format and is not it: a verdict of
    /// "none" at once, no later rule is waited for (a RIFF that is not a WAVE,
    /// a stream with a sync byte that does not repeat).
    Refuse,
}

type Rules = [fn(&[u8], bool) -> Rule; 10];

const RULES: Rules = [annexb, riff, y4m, flv, ff, multipart, ts, m2ts, junk_jpeg, nothing];

/// The format of a stream from its first bytes, which may be the whole of it
/// or not yet.
pub fn sniff(data: &[u8]) -> Sniff {
    run(data, false)
}

/// The same when the input has ended: nothing more is coming, so a rule that
/// waited for more decides with what there is (a file of one ADTS frame, a
/// TS of two packets).
pub fn sniff_at_end(data: &[u8]) -> Sniff {
    run(data, true)
}

fn run(data: &[u8], end: bool) -> Sniff {
    if data.is_empty() {
        return if end { Sniff::Not } else { Sniff::NeedMore(1) };
    }
    // What a server answers with, and the media of other formats, are named by
    // their signature: the verdict is none at once.
    if identify(data).is_some() {
        return Sniff::Not;
    }
    for rule in RULES {
        match rule(data, end) {
            Rule::Yes(format, skip) => return Sniff::Is(format, skip.min(data.len())),
            Rule::Need(wanted) if !end && data.len() < MAX_SNIFF => {
                return Sniff::NeedMore(wanted.clamp(data.len() + 1, MAX_SNIFF));
            }
            Rule::Refuse => return Sniff::Not,
            Rule::Need(_) | Rule::No => {}
        }
    }
    Sniff::Not
}

fn nothing(_: &[u8], _: bool) -> Rule {
    Rule::No
}

/// `lit` at the start: `Ok`, or the rule's answer when it is not (no, or the
/// input is a prefix of it and more is needed).
pub(crate) fn literal(data: &[u8], lit: &[u8]) -> Result<(), Rule> {
    match data.get(..lit.len()) {
        Some(head) if head == lit => Ok(()),
        Some(_) => Err(Rule::No),
        None if lit.starts_with(data) => Err(Rule::Need(lit.len())),
        None => Err(Rule::No),
    }
}

fn riff(data: &[u8], _: bool) -> Rule {
    if let Err(rule) = literal(data, b"RIFF") {
        return rule;
    }
    match data.get(8..12) {
        Some(b"WAVE") => Rule::Yes(Format::Wav, 0),
        Some(_) => Rule::Refuse,
        None => Rule::Need(12),
    }
}

fn y4m(data: &[u8], _: bool) -> Rule {
    if let Err(rule) = literal(data, b"YUV4MPEG2") {
        return rule;
    }
    match data.get(9) {
        Some(b' ' | b'\n') => Rule::Yes(Format::Y4m, 0),
        Some(_) => Rule::Refuse,
        None => Rule::Need(10),
    }
}

/// `FLV`, version 1, the reserved flag bits clear, a header of 9 bytes.
fn flv(data: &[u8], _: bool) -> Rule {
    if let Err(rule) = literal(data, b"FLV") {
        return rule;
    }
    match data.get(3) {
        Some(1) => {}
        Some(_) => return Rule::Refuse,
        None => return Rule::Need(4),
    }
    match data.get(4..9) {
        Some([flags, 0, 0, 0, 9]) if flags & 0xfa == 0 => Rule::Yes(Format::Flv, 0),
        Some(_) => Rule::Refuse,
        None => Rule::Need(9),
    }
}

/// A marker a JPEG may begin with after SOI: APPn, DQT, DHT, SOFn, DRI, COM.
pub(crate) fn first_marker(b: u8) -> bool {
    matches!(b, 0xc0..=0xcf | 0xdb | 0xdd | 0xe0..=0xef | 0xfe)
}

/// What starts with 0xFF: a JPEG picture, or ADTS.
fn ff(data: &[u8], end: bool) -> Rule {
    if data.first() != Some(&0xff) {
        return Rule::No;
    }
    match data.get(1) {
        None => Rule::Need(2),
        Some(0xd8) => match data.get(2..4) {
            Some([0xff, marker]) if first_marker(*marker) => Rule::Yes(Format::Mjpeg, 0),
            Some(_) => Rule::Refuse,
            None => Rule::Need(4),
        },
        Some(b) if b & 0xf6 == 0xf0 => adts(data, end),
        Some(_) => Rule::Refuse,
    }
}

/// A byte of a multipart boundary (RFC 2046, less the space, which a boundary
/// of a camera never holds and a line of prose does).
fn boundary_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"'()+_,-./:=?".contains(&b)
}

/// `--boundary` and a line end, then a header line of the part (`Content-`).
fn multipart(data: &[u8], _: bool) -> Rule {
    if let Err(rule) = literal(data, b"--") {
        return rule;
    }
    let rest = data.get(2..).unwrap_or_default();
    let Some(line) = rest.iter().position(|b| *b == b'\r' || *b == b'\n') else {
        let bad = rest.iter().any(|b| !boundary_byte(*b));
        return if bad || rest.len() > 70 { Rule::Refuse } else { Rule::Need(data.len() + 1) };
    };
    let boundary = rest.get(..line).unwrap_or_default();
    // A rule of dashes ("---", a Markdown line) is not a boundary.
    let named = boundary.iter().any(u8::is_ascii_alphanumeric);
    if !named || boundary.len() > 70 || !boundary.iter().all(|b| boundary_byte(*b)) {
        return Rule::Refuse;
    }
    let after = rest.get(line..).unwrap_or_default();
    let body = match after {
        [b'\r', b'\n', body @ ..] => body,
        [b'\n', body @ ..] => body,
        [b'\r'] => return Rule::Need(data.len() + 1),
        _ => return Rule::Refuse,
    };
    const PART_HEADER: &[u8] = b"content-";
    let wanted = body.len().min(PART_HEADER.len());
    let shown = body.get(..wanted).unwrap_or_default();
    if !shown.eq_ignore_ascii_case(PART_HEADER.get(..wanted).unwrap_or_default()) {
        return Rule::Refuse;
    }
    if wanted < PART_HEADER.len() { Rule::Need(data.len() + 1) } else { Rule::Yes(Format::MultipartJpeg, 0) }
}

/// The strides a transport stream has. 192 is M2TS (a 4-byte header before
/// each packet, its sync byte at 4) or a trailer after it (sync at 0).
const STRIDES: [usize; 3] = [188, 192, 204];

/// The sync byte repeated on four strides in a row (the first and three
/// after it), from `phase`.
fn syncs(data: &[u8], phase: usize, strides: &[usize], end: bool) -> Rule {
    let mut alive = Vec::new();
    for &stride in strides {
        let mut ok = true;
        let mut seen = 0;
        for k in 0..4 {
            match data.get(phase + k * stride) {
                Some(0x47) => seen += 1,
                Some(_) => {
                    ok = false;
                    break;
                }
                None => break,
            }
        }
        if !ok {
            continue;
        }
        if seen == 4 {
            return Rule::Yes(Format::MpegTs { stride: stride as u16 }, 0);
        }
        alive.push((stride, seen));
    }
    if end {
        // A file of two or three packets: every sync it has holds, and it is whole packets.
        let whole = |stride: usize, seen: usize| seen >= 2 && data.len() == seen * stride;
        if let Some(&(stride, _)) = alive.iter().find(|(s, seen)| whole(*s, *seen)) {
            return Rule::Yes(Format::MpegTs { stride: stride as u16 }, 0);
        }
        return Rule::Refuse;
    }
    // The next sync byte nobody has seen yet, on the strides still possible.
    match alive.iter().map(|(stride, seen)| phase + seen * stride + 1).min() {
        Some(wanted) => Rule::Need(wanted),
        None => Rule::Refuse,
    }
}

fn ts(data: &[u8], end: bool) -> Rule {
    if data.first() != Some(&0x47) {
        return Rule::No;
    }
    match syncs(data, 0, &STRIDES, end) {
        // A byte 4 that is a sync byte too may be M2TS's, which is judged next.
        Rule::Refuse if data.get(4) == Some(&0x47) => Rule::No,
        rule => rule,
    }
}

/// M2TS: four bytes of time stamp, then the packet.
fn m2ts(data: &[u8], end: bool) -> Rule {
    match data.get(4) {
        None => return Rule::Need(5),
        Some(0x47) => {}
        Some(_) => return Rule::No,
    }
    syncs(data, 4, &[192], end)
}

#[cfg(test)]
#[path = "sniff_tests.rs"]
mod tests;
