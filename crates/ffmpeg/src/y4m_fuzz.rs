//! The harness of the YUV4MPEG2 reader, for the fuzz target `y4m_header`
//! (`fuzz/`) and the property tests: any bytes are a header, an incomplete one
//! or an error without a panic, the same way twice; what is a header is small,
//! ends at its first line end and has a frame size that follows from its
//! numbers; and the frames after it are walked to the same end whatever the way
//! the bytes are cut.

use crate::y4m_out::{Frames, Header, MAX_HEADER, MAX_SIDE, Y4mError, parse_header};

/// The walk of `body` in pieces of `cut` bytes: the frames and where it ended.
fn walk(header: &Header, body: &[u8], cut: usize) -> (u64, Result<(), Y4mError>) {
    let mut frames = Frames::after(header);
    for piece in body.chunks(cut.max(1)) {
        if let Err(error) = frames.feed(piece) {
            return (frames.done(), Err(error));
        }
    }
    (frames.done(), Ok(()))
}

/// The harness: the first byte is where the walk's first cut falls.
///
/// # Errors
///
/// The invariant that broke.
pub fn y4m_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&cut, data)) = data.split_first() else { return Ok(()) };
    let first = parse_header(data);
    if parse_header(data) != first {
        return Err("two readings of the same bytes differ".into());
    }
    let header = match first {
        Ok(header) => header,
        Err(Y4mError::Incomplete) => {
            // Not enough to tell: no line end in a header's length of bytes.
            return if data.len() < MAX_HEADER && !data.contains(&b'\n') {
                Ok(())
            } else {
                Err("Incomplete, yet the line is there or the header is too long".into())
            };
        }
        Err(_) => return Ok(()),
    };
    if header.length > MAX_HEADER || header.length > data.len() || data.get(header.length - 1) != Some(&b'\n') {
        return Err(format!("a header of {} bytes in {}", header.length, data.len()));
    }
    if !(1..=MAX_SIDE).contains(&header.width) || !(1..=MAX_SIDE).contains(&header.height) || header.rate.1 == 0 {
        return Err(format!("numbers out of bounds: {header:?}"));
    }
    let (pixels, frame) = (header.pixels(), header.frame_len());
    if frame < pixels || frame > pixels * 8 {
        return Err(format!("a frame of {frame} bytes for {pixels} pixels"));
    }
    // The header is read from the bytes up to its line end alone, and no shorter text is one.
    if parse_header(data.get(..header.length).unwrap_or_default()) != Ok(header) {
        return Err("the header alone reads differently".into());
    }
    if parse_header(data.get(..header.length - 1).unwrap_or_default()) != Err(Y4mError::Incomplete) {
        return Err("a header without its line end is not incomplete".into());
    }
    let body = data.get(header.length..).unwrap_or_default();
    let whole = walk(&header, body, body.len());
    for cut in [usize::from(cut), 1, 7] {
        if walk(&header, body, cut) != whole {
            return Err(format!("the walk differs when cut every {cut} bytes"));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "y4m_fuzz_tests.rs"]
mod tests;
