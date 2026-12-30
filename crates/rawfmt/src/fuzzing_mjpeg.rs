//! The harness of the `mjpeg_raw` fuzz target (`fuzz/`) and its property tests:
//! any bytes into the Motion JPEG reader, as a sequence of pictures or as
//! multipart parts, whole and cut. It returns an error naming the invariant
//! that broke.

use crate::format::Format;
use crate::reader::{ReaderOptions, Unit};
use crate::registry::Registry;

const MAX_INPUT: usize = 96 * 1024;
/// What the multipart parser holds beside one part: its headers, the delimiter
/// and the rest of its line.
const PART_ROOM: usize = 8 * 1024 + 200 + 256;

/// What one reading gave.
struct Read {
    pictures: Vec<Vec<u8>>,
    dropped: usize,
    refused: bool,
}

fn run(format: &Format, max: usize, data: &[u8], step: usize) -> Result<Read, String> {
    let options = ReaderOptions { max_frame_bytes: max, ..ReaderOptions::default() };
    let mut reader = Registry::builtin().build(format, &options).map_err(|e| e.to_string())?;
    let room = if *format == Format::Mjpeg { max + 1 } else { max + PART_ROOM };
    let mut units = Vec::new();
    let mut refused = false;
    for piece in data.chunks(step.max(1)) {
        if reader.push(piece, &mut units).is_err() {
            refused = true;
            break;
        }
        if reader.held() > room + step {
            return Err(format!("{} bytes held for a bound of {max} and reads of {step}", reader.held()));
        }
    }
    if !refused {
        reader.finish(&mut units);
    }
    let mut got = Read { pictures: Vec::new(), dropped: 0, refused };
    let (mut tracks, mut last) = (0, i64::MIN);
    for unit in units {
        match unit {
            Unit::Tracks(t) => {
                tracks += 1;
                for track in &t {
                    track.validate().map_err(|e| format!("a track that does not validate: {e}"))?;
                }
            }
            Unit::Frame(f) => {
                if tracks != 1 || !f.keyframe || f.track != 0 || f.pts <= last {
                    return Err(format!("a frame at {} after {last}, {tracks} track lists", f.pts));
                }
                last = f.pts;
                if f.data.len() > max || !f.data.starts_with(&[0xff, 0xd8]) || !f.data.ends_with(&[0xff, 0xd9]) {
                    return Err(format!("a picture of {} bytes that is not one", f.data.len()));
                }
                got.pictures.push(f.data.to_vec());
            }
            Unit::Note(_) => got.dropped += 1,
            Unit::Discontinuity => return Err("a discontinuity nothing asked for".to_owned()),
        }
    }
    Ok(got)
}

/// Any bytes as a Motion JPEG stream (the first byte says which framing and the
/// size of the cut, the second the bound on a picture). Every picture runs from
/// a start to an end of image within the bound, is a keyframe of the one track
/// and later than the one before; what is held stays within the bound and one
/// read; and the cut gives the pictures of the whole (when nothing was over the
/// bound; a multipart stream may only be refused sooner when cut).
pub fn mjpeg_raw(input: &[u8]) -> Result<(), String> {
    let Some((&[mode, bound], rest)) = input.split_first_chunk::<2>() else { return Ok(()) };
    let format = if mode & 1 == 0 { Format::Mjpeg } else { Format::MultipartJpeg };
    let step = usize::from(mode >> 1) + 1;
    let max = 64 * (usize::from(bound) + 1);
    let data = rest.get(..rest.len().min(MAX_INPUT)).unwrap_or_default();
    let cut = run(&format, max, data, step)?;
    let whole = run(&format, max, data, data.len().max(1))?;
    let common = cut.pictures.len().min(whole.pictures.len());
    let prefix = cut.pictures.get(..common) == whole.pictures.get(..common);
    let same = match format {
        // A picture over the bound makes the splitter drop what it holds,
        // which depends on the reads.
        Format::Mjpeg => {
            cut.dropped + whole.dropped > 0 || (cut.pictures == whole.pictures && cut.refused == whole.refused)
        }
        _ if cut.refused || whole.refused => prefix && (cut.refused || !whole.refused),
        _ => cut.pictures == whole.pictures,
    };
    if same {
        Ok(())
    } else {
        Err(format!(
            "cut every {step} bytes: {} pictures (refused: {}), whole: {} ({})",
            cut.pictures.len(),
            cut.refused,
            whole.pictures.len(),
            whole.refused
        ))
    }
}
