//! Multipart in the sniffer: a boundary line, then the head of the first part.
//!
//! go2rtc takes any stream that starts with `--`. Here the boundary line is
//! checked, then the lines after it must be the head of a part: header fields
//! until a `Content-` one, or none and a picture. What go2rtc's reader takes of
//! a camera is taken (another header first, the boundary sent twice), so is
//! what RFC 2046 allows and go2rtc refuses (line ends before the first
//! delimiter).

use crate::format::Format;
use crate::sniff::{Rule, literal};

/// Line-end bytes that may come before the first delimiter.
const MAX_LEAD: usize = 4;
/// The most of a boundary line and its part's head that is read.
const MAX_HEAD: usize = 1024;
/// The longest boundary (RFC 2046).
const MAX_BOUNDARY: usize = 70;
/// Delimiter lines that may follow the first one with nothing between.
const MAX_AGAIN: usize = 2;

/// The bytes of a boundary so far (RFC 2046), with no space first: "-- a
/// comment" is a line of prose, and a space inside is told from one by the
/// part's head.
fn boundary(text: &[u8]) -> bool {
    let byte = |b: &u8| b.is_ascii_alphanumeric() || b" '()+_,-./:=?".contains(b);
    text.len() <= MAX_BOUNDARY && text.first() != Some(&b' ') && text.iter().all(byte)
}

/// A byte of a header field's name.
fn name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

/// The first line of `data` without its end, and what follows it; `None`
/// while it has no end.
fn line(data: &[u8]) -> Option<(&[u8], &[u8])> {
    let at = data.iter().position(|b| *b == b'\n')?;
    let text = data.get(..at)?;
    let text = text.strip_suffix(b"\r").unwrap_or(text);
    Some((text, data.get(at + 1..)?))
}

/// What the bytes after the boundary line say.
enum Head {
    Part,
    Not,
    /// More bytes would tell.
    More,
}

/// A line of a head that is still arriving. Before any header field a line
/// that opens with `--` is a delimiter sent again, judged as one: a boundary
/// has bytes a field's name has not.
fn partial(text: &[u8], fields: bool) -> Head {
    let sent = text.strip_suffix(b"\r").unwrap_or(text);
    let so_far = match sent.strip_prefix(b"--") {
        Some(named) if !fields => boundary(named),
        _ => {
            let name = text.iter().position(|b| *b == b':').and_then(|at| text.get(..at)).unwrap_or(sent);
            name.iter().all(|b| name_byte(*b))
        }
    };
    if so_far { Head::More } else { Head::Not }
}

fn part_head(mut rest: &[u8]) -> Head {
    const CONTENT: &[u8] = b"content-";
    let mut again = 0;
    let mut fields = false;
    loop {
        if rest.get(..CONTENT.len()).is_some_and(|h| h.eq_ignore_ascii_case(CONTENT)) {
            return Head::Part;
        }
        // A delimiter past the last one allowed is refused as soon as it opens.
        let Some((text, after)) = line(rest) else {
            return if !fields && again == MAX_AGAIN && rest.starts_with(b"--") {
                Head::Not
            } else {
                partial(rest, fields)
            };
        };
        if text.is_empty() {
            // The head ends with no `Content-` field: a picture says it all the same.
            let picture: &[u8] = &[0xff, 0xd8, 0xff];
            return match after.get(..picture.len()) {
                Some(start) if start == picture => Head::Part,
                None if picture.starts_with(after) => Head::More,
                _ => Head::Not,
            };
        }
        if !fields && let Some(named) = text.strip_prefix(b"--") {
            again += 1;
            if again > MAX_AGAIN || !boundary(named) {
                return Head::Not;
            }
        } else {
            let colon = text.iter().position(|b| *b == b':');
            let name = colon.and_then(|at| text.get(..at)).unwrap_or_default();
            if name.is_empty() || !name.iter().all(|b| name_byte(*b)) {
                return Head::Not;
            }
            fields = true;
        }
        rest = after;
    }
}

/// `--boundary` and a line end, then the head of a part.
pub(crate) fn multipart(data: &[u8], _: bool) -> Rule {
    let lead = data.iter().take(MAX_LEAD).take_while(|b| matches!(b, b'\r' | b'\n')).count();
    // With line ends in front, "not multipart" leaves the stream to the later
    // rules (a picture behind junk).
    let no = if lead == 0 { Rule::Refuse } else { Rule::No };
    let body = data.get(lead..).unwrap_or_default();
    let region = body.get(..body.len().min(MAX_HEAD)).unwrap_or_default();
    let more = if region.len() < MAX_HEAD { Rule::Need(data.len() + 1) } else { no };
    if let Err(rule) = literal(region, b"--") {
        return match rule {
            Rule::Need(wanted) => Rule::Need(lead + wanted),
            other => other,
        };
    }
    let named = region.get(2..).unwrap_or_default();
    let Some((name, rest)) = line(named) else {
        let sent = named.strip_suffix(b"\r").unwrap_or(named);
        return if boundary(sent) { more } else { no };
    };
    // A rule of dashes ("---", a Markdown line) is not a boundary.
    if !boundary(name) || !name.iter().any(u8::is_ascii_alphanumeric) {
        return no;
    }
    match part_head(rest) {
        Head::Part => Rule::Yes(Format::MultipartJpeg, lead),
        Head::Not => no,
        Head::More => more,
    }
}
