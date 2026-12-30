//! The harness of the `raw_sniff` fuzz target (`fuzz/`) and its property
//! tests: any bytes into the sniffer, cut at any size. It returns an error
//! naming the invariant that broke; a panic is a defect by itself.

pub use crate::fuzzing_adts::adts_stream;
pub use crate::fuzzing_annexb::annexb_stream;
pub use crate::fuzzing_mjpeg::mjpeg_raw;
pub use crate::fuzzing_pcm::pcm_stream;
use crate::sniff::{MAX_SNIFF, Sniff, sniff, sniff_at_end};

/// Any bytes, cut every `n` bytes (`n` from the first byte): the verdict at
/// each cut is more bytes needed or the one it stays at, a skip is within the
/// bytes, a number of bytes asked for is more than there are and within
/// `MAX_SNIFF`, a stride is a transport stream's, and at the end of the input
/// nothing is left undecided and nothing decided moves.
pub fn sniff_bytes(input: &[u8]) -> Result<(), String> {
    let Some((&seed, rest)) = input.split_first() else { return Ok(()) };
    let step = usize::from(seed % 97) + 1;
    let data = rest.get(..rest.len().min(MAX_SNIFF + 4096)).unwrap_or_default();
    let mut decided: Option<Sniff> = None;
    let mut cut = 0;
    loop {
        let prefix = data.get(..cut).unwrap_or_default();
        let seen = sniff(prefix);
        let end = sniff_at_end(prefix);
        match seen {
            Sniff::NeedMore(wanted) => {
                if let Some(before) = decided {
                    return Err(format!("{before:?} became undecided at {cut} bytes"));
                }
                if wanted <= cut || wanted > MAX_SNIFF {
                    return Err(format!("{cut} bytes: NeedMore({wanted})"));
                }
            }
            Sniff::Is(format, skip) => {
                if skip > cut {
                    return Err(format!("{cut} bytes: skip {skip}"));
                }
                if let crate::Format::MpegTs { stride } = format
                    && ![188, 192, 204].contains(&stride)
                {
                    return Err(format!("stride {stride}"));
                }
            }
            Sniff::Not => {}
        }
        if !matches!(seen, Sniff::NeedMore(_)) {
            if decided.is_some_and(|before| before != seen) {
                return Err(format!("{decided:?} became {seen:?} at {cut} bytes"));
            }
            decided = Some(seen);
            if end != seen {
                return Err(format!("{cut} bytes: {seen:?} while there is more, {end:?} at the end"));
            }
        }
        match end {
            Sniff::NeedMore(_) => return Err(format!("{cut} bytes: undecided at the end of the input")),
            Sniff::Is(_, skip) if skip > cut => return Err(format!("{cut} bytes: skip {skip} at the end")),
            _ => {}
        }
        if cut == data.len() {
            return Ok(());
        }
        cut = (cut + step).min(data.len());
    }
}
