//! The one parser of `stream.y4m` (F16 FFRAW3): a header check and a frame walk
//! over what FFmpeg writes on its standard output.
//!
//! The route passes FFmpeg's bytes through; what it reads of them is the header
//! line (`YUV4MPEG2` within [`MAX_HEADER`] bytes: the picture's size, its rate and
//! its colour space, so the size can be held to `api.y4m_max_pixels` whatever the
//! `raw` template says) and the `FRAME` lines (each must be where the header's
//! frame size puts it: a template that writes something else than the file it
//! promises is cut, not passed on to a client that parses it). The rest is not
//! looked at: no picture is copied or held.

use thiserror::Error;

/// The longest header line, `YUV4MPEG2` and the newline included (FFmpeg's is about 60).
pub const MAX_HEADER: usize = 256;
/// The longest `FRAME` line, parameters included.
pub const MAX_FRAME_LINE: usize = 128;
/// The largest side the header may name.
pub const MAX_SIDE: u32 = 32768;

/// Why a file is not the one the route promised.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Y4mError {
    /// Fewer bytes than a header, and no end of line yet.
    #[error("the header is not complete")]
    Incomplete,
    /// The first bytes are not `YUV4MPEG2` and a space.
    #[error("not a YUV4MPEG2 file")]
    NotY4m,
    /// No end of line within [`MAX_HEADER`] bytes.
    #[error("a header longer than {MAX_HEADER} bytes")]
    TooLong,
    /// A tag the file is not usable with.
    #[error("bad header: {0}")]
    Bad(&'static str),
    /// A `FRAME` line where there is none, or a frame that is not whole.
    #[error("bad frame: {0}")]
    Frame(&'static str),
}

/// What the file holds a picture as (`C`; FFmpeg writes the first six).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chroma {
    /// `mono`: the luma only (go2rtc's `gray8`).
    Mono,
    /// `420jpeg`, `420mpeg2`, `420paldv`.
    C420,
    /// `422`.
    C422,
    /// `444`.
    C444,
    /// `411`.
    C411,
    /// `444alpha`.
    C444Alpha,
}

/// The header of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Pixels wide.
    pub width: u32,
    /// Pixels high.
    pub height: u32,
    /// Pictures a second, as `numerator:denominator`.
    pub rate: (u32, u32),
    /// The colour space.
    pub chroma: Chroma,
    /// Bytes per sample (1; 2 for the deep colour spaces).
    pub depth: u8,
    /// Bytes the header line takes, its newline included.
    pub length: usize,
}

impl Header {
    /// Pixels in a picture.
    #[must_use]
    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    /// Bytes of a frame after its `FRAME` line.
    #[must_use]
    pub fn frame_len(&self) -> u64 {
        let (w, h) = (u64::from(self.width), u64::from(self.height));
        let half = |n: u64| n.div_ceil(2);
        let samples = match self.chroma {
            Chroma::Mono => w * h,
            Chroma::C420 => w * h + 2 * half(w) * half(h),
            Chroma::C422 => w * h + 2 * half(w) * h,
            Chroma::C444 => 3 * w * h,
            Chroma::C411 => w * h + 2 * w.div_ceil(4) * h,
            Chroma::C444Alpha => 4 * w * h,
        };
        samples * u64::from(self.depth)
    }
}

/// The colour space a `C` tag names, and its bytes a sample.
fn chroma(tag: &str) -> Option<(Chroma, u8)> {
    let (base, depth) = match tag.split_once('p') {
        Some((base, bits)) if !bits.is_empty() && bits.bytes().all(|b| b.is_ascii_digit()) => {
            (base, if bits == "8" { 1 } else { 2 })
        }
        _ => (tag, 1),
    };
    if let Some(bits) = base.strip_prefix("mono") {
        return match bits {
            "" => Some((Chroma::Mono, 1)),
            "9" | "10" | "12" | "14" | "16" => Some((Chroma::Mono, 2)),
            _ => None,
        };
    }
    let kind = match base {
        "420" | "420jpeg" | "420mpeg2" | "420paldv" => Chroma::C420,
        "422" => Chroma::C422,
        "444" => Chroma::C444,
        "411" => Chroma::C411,
        "444alpha" => Chroma::C444Alpha,
        _ => return None,
    };
    Some((kind, depth))
}

/// A whole number tag.
fn number(text: &str) -> Option<u32> {
    if text.is_empty() || text.len() > 6 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// The header at the start of `data`.
///
/// # Errors
/// [`Y4mError::Incomplete`] while there is no end of line yet (read more);
/// the others when what is there cannot be the file of a camera's picture.
pub fn parse_header(data: &[u8]) -> Result<Header, Y4mError> {
    const MAGIC: &[u8] = b"YUV4MPEG2";
    let shown = data.get(..data.len().min(MAGIC.len())).unwrap_or_default();
    if !MAGIC.starts_with(shown) {
        return Err(Y4mError::NotY4m);
    }
    let Some(end) = data.iter().take(MAX_HEADER).position(|b| *b == b'\n') else {
        return if data.len() >= MAX_HEADER { Err(Y4mError::TooLong) } else { Err(Y4mError::Incomplete) };
    };
    let line = data.get(..end).unwrap_or_default();
    let Some(rest) = line.strip_prefix(MAGIC) else { return Err(Y4mError::NotY4m) };
    let text = std::str::from_utf8(rest).map_err(|_| Y4mError::Bad("not text"))?;
    let (mut width, mut height, mut rate, mut kind) = (None, None, None, None);
    if !text.is_empty() && !text.starts_with(' ') {
        return Err(Y4mError::NotY4m);
    }
    for tag in text.split(' ').filter(|t| !t.is_empty()) {
        // A tag starts with one ASCII letter: anything else (a multi-byte character
        // included) is not one, and splitting inside it would panic.
        let Some((key, value)) = tag.split_at_checked(1) else { return Err(Y4mError::Bad("tag")) };
        match key {
            "W" => width = Some(number(value).ok_or(Y4mError::Bad("width"))?),
            "H" => height = Some(number(value).ok_or(Y4mError::Bad("height"))?),
            "F" => {
                let (n, d) = value.split_once(':').ok_or(Y4mError::Bad("rate"))?;
                rate = Some((number(n).ok_or(Y4mError::Bad("rate"))?, number(d).ok_or(Y4mError::Bad("rate"))?));
            }
            "C" => kind = Some(chroma(value).ok_or(Y4mError::Bad("colour space"))?),
            // Interlacing, aspect and comments: not needed to cut the frames.
            _ => {}
        }
    }
    let (Some(width), Some(height)) = (width, height) else { return Err(Y4mError::Bad("no size")) };
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return Err(Y4mError::Bad("size"));
    }
    let rate = rate.unwrap_or((25, 1));
    if rate.1 == 0 {
        return Err(Y4mError::Bad("rate"));
    }
    // YUV4MPEG2's default colour space is 4:2:0.
    let (chroma, depth) = kind.unwrap_or((Chroma::C420, 1));
    Ok(Header { width, height, rate, chroma, depth, length: end + 1 })
}

/// Where a walk is in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    /// In a `FRAME` line, `seen` bytes of it read.
    Line { seen: usize },
    /// In a frame's data, `left` bytes to go.
    Data { left: u64 },
}

/// Walks the frames of a file, whatever the way its bytes are cut.
#[derive(Debug, Clone)]
pub struct Frames {
    frame_len: u64,
    at: At,
    done: u64,
}

impl Frames {
    /// A walk of the file `header` starts, at the byte after it.
    #[must_use]
    pub fn after(header: &Header) -> Self {
        Self { frame_len: header.frame_len(), at: At::Line { seen: 0 }, done: 0 }
    }

    /// Whole frames walked so far.
    #[must_use]
    pub fn done(&self) -> u64 {
        self.done
    }

    /// Reads on over `chunk`: the frames it completes, or what is wrong.
    ///
    /// # Errors
    /// [`Y4mError::Frame`] when a frame line is not `FRAME` and its parameters
    /// or is longer than [`MAX_FRAME_LINE`]. A frame cut short by the end of the
    /// file is not seen here (the walk knows only bytes that came).
    pub fn feed(&mut self, mut chunk: &[u8]) -> Result<u64, Y4mError> {
        let before = self.done;
        while !chunk.is_empty() {
            match self.at {
                At::Data { left } => {
                    let take = u64::try_from(chunk.len()).unwrap_or(u64::MAX).min(left);
                    chunk = chunk.get(usize::try_from(take).unwrap_or(chunk.len())..).unwrap_or_default();
                    self.at = if take == left {
                        self.done += 1;
                        At::Line { seen: 0 }
                    } else {
                        At::Data { left: left - take }
                    };
                }
                At::Line { seen } => {
                    let (&byte, rest) = chunk.split_first().ok_or(Y4mError::Frame("no byte"))?;
                    chunk = rest;
                    let seen = seen + 1;
                    let ok = match seen {
                        1..=5 => b"FRAME".get(seen - 1) == Some(&byte),
                        6 => byte == b' ' || byte == b'\n',
                        _ => true,
                    };
                    if !ok {
                        return Err(Y4mError::Frame("not a FRAME line"));
                    }
                    if byte == b'\n' {
                        self.at = At::Data { left: self.frame_len };
                    } else if seen > MAX_FRAME_LINE {
                        return Err(Y4mError::Frame("a FRAME line too long"));
                    } else {
                        self.at = At::Line { seen };
                    }
                }
            }
        }
        Ok(self.done - before)
    }
}

#[cfg(test)]
#[path = "y4m_out_tests.rs"]
mod tests;
