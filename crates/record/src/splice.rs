//! The `udta/mtxi` box put into the `moov` of an init segment: what makes a
//! recording's segment the next of its run for a reader that knows MediaMTX's
//! files.
//!
//! `oxrtc-mp4`'s writer makes `ftyp` and `moov` with no `udta`; the box is
//! added here, where the run and the segment's number are known, and not in
//! the writer, which knows neither.

use oxrtc_recstore::Mtxi;

/// Where a box starts and ends in a buffer, and its type.
struct Boxed {
    start: usize,
    end: usize,
    kind: [u8; 4],
}

/// The box that starts at `at` in `buf`: `None` for a size that is not a plain
/// 32-bit one inside `buf`.
fn boxed(buf: &[u8], at: usize) -> Option<Boxed> {
    let head = buf.get(at..at.checked_add(8)?)?;
    let (size, kind) = head.split_first_chunk::<4>()?;
    let kind = *kind.first_chunk::<4>()?;
    let size = usize::try_from(u32::from_be_bytes(*size)).ok()?;
    let end = at.checked_add(size)?;
    (size >= 8 && end <= buf.len()).then_some(Boxed { start: at, end, kind })
}

/// The first box of type `kind` among those that fill `buf[from..to]`.
fn find(buf: &[u8], from: usize, to: usize, kind: &[u8; 4]) -> Option<Boxed> {
    let mut at = from;
    // An init segment holds a handful of boxes on a level.
    for _ in 0..256 {
        if at >= to {
            return None;
        }
        let found = boxed(buf, at)?;
        if found.end > to {
            return None;
        }
        if &found.kind == kind {
            return Some(found);
        }
        at = found.end;
    }
    None
}

/// `init` with `mtxi` as the last box of a `moov/udta`, made if the `moov` has
/// none. `None` when `init` has no `moov` this can read (nothing is then
/// written).
pub fn with_mtxi(init: &[u8], mtxi: &Mtxi) -> Option<Vec<u8>> {
    let moov = find(init, 0, init.len(), b"moov")?;
    let added = mtxi.to_box();
    let udta = find(init, moov.start + 8, moov.end, b"udta");
    let grown = |size: usize, by: usize| u32::try_from(size.checked_add(by)?).ok().map(u32::to_be_bytes);
    let mut out = Vec::with_capacity(init.len() + added.len() + 8);
    match udta {
        Some(udta) => {
            // The new box goes at the end of the existing `udta`, and both
            // sizes grow with it.
            out.extend_from_slice(init.get(..moov.start)?);
            out.extend_from_slice(&grown(moov.end - moov.start, added.len())?);
            out.extend_from_slice(init.get(moov.start + 4..udta.start)?);
            out.extend_from_slice(&grown(udta.end - udta.start, added.len())?);
            out.extend_from_slice(init.get(udta.start + 4..udta.end)?);
            out.extend_from_slice(&added);
            out.extend_from_slice(init.get(udta.end..)?);
        }
        None => {
            out.extend_from_slice(init.get(..moov.start)?);
            out.extend_from_slice(&grown(moov.end - moov.start, added.len() + 8)?);
            out.extend_from_slice(init.get(moov.start + 4..moov.end)?);
            out.extend_from_slice(&grown(8, added.len())?);
            out.extend_from_slice(b"udta");
            out.extend_from_slice(&added);
            out.extend_from_slice(init.get(moov.end..)?);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mtxi() -> Mtxi {
        Mtxi { stream_id: [7; 16], segment_number: 3, dts_ns: 1_500_000_000, wall_ns: 1_700_000_000_123_456_000 }
    }

    fn make(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(body.len() + 8).unwrap_or(0).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn init(moov_body: &[u8]) -> Vec<u8> {
        let mut out = make(b"ftyp", b"mp42\0\0\0\0mp42");
        out.extend(make(b"moov", moov_body));
        out
    }

    #[test]
    fn a_moov_with_no_udta_gets_one() {
        let source = init(&make(b"mvhd", &[0; 100]));
        let out = with_mtxi(&source, &mtxi()).expect("spliced");
        assert_eq!(out.len(), source.len() + 60);
        assert_eq!(Mtxi::find(&out), Some(mtxi()));
        // Everything that was there is still there, in order.
        assert_eq!(out.get(..20), source.get(..20), "the ftyp is untouched");
        let moov = find(&out, 0, out.len(), b"moov").expect("moov");
        assert_eq!(moov.end, out.len());
        assert!(find(&out, moov.start + 8, moov.end, b"mvhd").is_some());
    }

    #[test]
    fn a_moov_with_a_udta_gets_the_box_inside_it() {
        let udta = make(b"udta", &make(b"meta", &[1, 2, 3, 4]));
        let mut body = make(b"mvhd", &[0; 20]);
        body.extend(&udta);
        body.extend(make(b"trak", &[]));
        let source = init(&body);
        let out = with_mtxi(&source, &mtxi()).expect("spliced");
        assert_eq!(out.len(), source.len() + 52);
        assert_eq!(Mtxi::find(&out), Some(mtxi()));
        let moov = find(&out, 0, out.len(), b"moov").expect("moov");
        assert!(find(&out, moov.start + 8, moov.end, b"trak").is_some(), "what followed the udta is kept");
    }

    #[test]
    fn what_has_no_moov_is_refused() {
        assert!(with_mtxi(&make(b"ftyp", b"mp42"), &mtxi()).is_none());
        assert!(with_mtxi(b"", &mtxi()).is_none());
        // A size that runs past the buffer.
        let mut cut = init(&make(b"mvhd", &[0; 100]));
        cut.truncate(cut.len() - 10);
        assert!(with_mtxi(&cut, &mtxi()).is_none());
    }
}
