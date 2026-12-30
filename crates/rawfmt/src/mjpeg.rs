//! Motion JPEG with no HTTP head: pictures one after the other (`ffmpeg -f
//! mjpeg`), or `multipart/x-mixed-replace` parts straight on a socket or a
//! pipe (`-f mpjpeg`). The bytes of a picture are published as they came.
//!
//! The cutting is not this module's: the pictures of a sequence are cut by
//! [`oxrtc_core::jpeg::Splitter`] (which walks the segments, so an Exif
//! thumbnail's end of image ends nothing) and the parts by
//! [`crate::multipart::Parser`], the one an HTTP webcam is read with.
//!
//! go2rtc's `pkg/magic/mjpeg` splits at every `FF D9 FF D8` and dates each
//! picture with the clock of its arrival; here the pictures are dated by
//! `#fps=` or by the pace they come at ([`Dater`]), so a burst read from a
//! socket keeps its spacing.
//!
//! Bounds: a picture of at most [`MAX_PICTURE_BYTES`] (or the sink's bound), and
//! the first one must start within that many bytes: a stream joined inside a
//! picture holds its rest first, and what holds no picture at all is refused.

use std::sync::Arc;

use bytes::Bytes;
use oxrtc_core::jpeg::{MAX_PICTURE_BYTES, SplitError, Splitter};
use oxrtc_core::{Codec, Frame, TrackInfo};
use tokio::time::Instant;

use crate::dater::{Dater, fps_rate};
use crate::format::Format;
use crate::multipart::Parser;
use crate::reader::{Dating, Note, RawError, RawReader, ReaderOptions, Unit};
use crate::registry::Factory;

/// The head of the first part, which lies before its picture.
const FIRST_HEAD: usize = 16 * 1024;

/// The factory of the `mjpeg` and `mpjpeg` families.
pub(crate) fn factory() -> Factory {
    Arc::new(|format, options| match format {
        Format::Mjpeg => Ok(Box::new(Jpegs::new(false, options)?) as Box<dyn RawReader>),
        Format::MultipartJpeg => Ok(Box::new(Jpegs::new(true, options)?)),
        other => Err(RawError::Unsupported(crate::unsupported_text(other))),
    })
}

/// A reader of pictures, in either framing.
#[derive(Debug)]
pub(crate) struct Jpegs {
    cut: Cut,
    out: Timeline,
    limit: usize,
    /// Bytes taken until the first picture.
    taken: usize,
}

#[derive(Debug)]
enum Cut {
    Sequence(Splitter),
    Parts(Parser),
}

/// What turns a picture into units.
#[derive(Debug)]
struct Timeline {
    dater: Dater,
    announced: bool,
}

impl Timeline {
    fn picture(&mut self, picture: Bytes, out: &mut Vec<Unit>) {
        if !self.announced {
            self.announced = true;
            out.push(Unit::Tracks(vec![TrackInfo::video(Codec::Jpeg)]));
        }
        let pts = self.dater.next(Instant::now(), false);
        out.push(Unit::Frame(Frame::new(0, pts, true, picture)));
    }
}

/// The whole picture a part holds, from its start of image to its last end of
/// image: a part cut short has no end, and padding after it goes. (The scan
/// runs from the end, so it costs nothing on a well-formed picture.)
fn whole(mut data: Bytes) -> Option<Bytes> {
    let lead = data.iter().take_while(|b| matches!(b, b'\r' | b'\n' | 0)).count();
    let mut picture = data.split_off(lead);
    if !picture.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let end = picture.windows(2).rposition(|w| w == [0xff, 0xd9])?;
    picture.truncate(end + 2);
    Some(picture)
}

/// A dropped part or picture.
fn dropped(what: &'static str, bytes: usize) -> Unit {
    Unit::Note(Note::Dropped { what, bytes })
}

impl Jpegs {
    fn new(parts: bool, options: &ReaderOptions) -> Result<Self, RawError> {
        let limit = match options.max_frame_bytes {
            0 => MAX_PICTURE_BYTES,
            n => n.min(MAX_PICTURE_BYTES),
        };
        let cut = if parts { Cut::Parts(Parser::new(None, limit)) } else { Cut::Sequence(Splitter::new(limit)) };
        let dater = match fps_rate(options.fps)? {
            Some(rate) => Dater::at_rate(rate, None, false),
            None => Dater::Unset,
        };
        Ok(Self { cut, out: Timeline { dater, announced: false }, limit, taken: 0 })
    }

    /// Refuses a stream whose first picture does not start within the bound:
    /// `first` is that picture's length when it is in hand, else 0. The same
    /// verdict whatever the cut of the bytes.
    fn check_lead(&self, first: usize) -> Result<(), RawError> {
        let room = match self.cut {
            Cut::Sequence(_) => self.limit,
            Cut::Parts(_) => self.limit + FIRST_HEAD,
        };
        let lead = self.taken.saturating_sub(self.held()).saturating_sub(first);
        if lead > room {
            return Err(RawError::Protocol(format!("no JPEG picture within {room} bytes")));
        }
        Ok(())
    }
}

impl RawReader for Jpegs {
    fn push(&mut self, data: &[u8], out: &mut Vec<Unit>) -> Result<(), RawError> {
        if !self.out.announced {
            self.taken = self.taken.saturating_add(data.len());
        }
        match &mut self.cut {
            Cut::Sequence(splitter) => splitter.push(data),
            // Past the closing delimiter nothing is read.
            Cut::Parts(parser) if !parser.is_done() => parser.push(data),
            Cut::Parts(_) => {}
        }
        loop {
            let picture = match &mut self.cut {
                Cut::Sequence(splitter) => match splitter.next_picture() {
                    Ok(Some(picture)) => picture,
                    Ok(None) => break,
                    Err(SplitError::TooLarge(limit)) => {
                        out.push(dropped("a picture over the size limit", limit));
                        continue;
                    }
                },
                Cut::Parts(parser) => match parser.next_part().map_err(|e| RawError::Protocol(e.to_string()))? {
                    None => break,
                    Some(part) => {
                        let length = part.data.len();
                        let Some(picture) = whole(part.data) else {
                            out.push(dropped("a part that holds no whole picture", length));
                            continue;
                        };
                        picture
                    }
                },
            };
            if !self.out.announced {
                self.check_lead(picture.len())?;
            }
            self.out.picture(picture, out);
        }
        if !self.out.announced {
            self.check_lead(0)?;
        }
        Ok(())
    }

    fn finish(&mut self, out: &mut Vec<Unit>) {
        // A sequence's last picture has its end of image or is cut short; a
        // part with no length waits for a delimiter that will not come.
        if let Cut::Parts(parser) = &mut self.cut
            && let Some(picture) = parser.finish().and_then(|part| whole(part.data))
        {
            self.out.picture(picture, out);
        }
    }

    fn held(&self) -> usize {
        match &self.cut {
            Cut::Sequence(splitter) => splitter.buffered(),
            Cut::Parts(parser) => parser.buffered(),
        }
    }

    fn dating(&self) -> Dating {
        if self.out.dater.follows_stream() { Dating::Stream } else { Dating::Arrival }
    }

    fn paced(&self) -> bool {
        self.out.dater.follows_stream()
    }
}

#[cfg(test)]
#[path = "mjpeg_tests.rs"]
mod tests;
