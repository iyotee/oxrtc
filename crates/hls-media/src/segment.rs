//! The top level of a media segment: the `moof` boxes, where the `mdat` data
//! is, and what to count or skip (`styp`, `sidx`, `emsg`, `prft`, `free`...).
//!
//! A segment is whatever a server sent: its last box may be cut by a stall, a
//! box may declare 4 GiB, a size may be under its own header. The walk never
//! reads outside the bytes it was given and ends at the first box it cannot
//! place, saying why.

use crate::MAX_FRAGMENTS;

/// The boxes of a segment that matter, with where they are.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Layout<'a> {
    /// Each `moof`: where its box starts and its body.
    pub(crate) moofs: Vec<(usize, &'a [u8])>,
    /// Each `mdat`: where its data starts and ends (end = what arrived of it).
    pub(crate) mdats: Vec<(u64, u64)>,
    /// `emsg` boxes met (ID3, SCTE-35 and the other in-band events): counted, not read.
    pub(crate) emsg: u32,
    /// The segment ends inside a box.
    pub(crate) cut: bool,
    /// A box whose size cannot be: the walk stopped there.
    pub(crate) bad: bool,
    /// More than [`MAX_FRAGMENTS`] `moof`: the walk stopped there.
    pub(crate) too_many: bool,
}

pub(crate) fn layout(data: &[u8]) -> Layout<'_> {
    let mut out = Layout::default();
    let mut pos = 0usize;
    while pos < data.len() {
        let Some(rest) = data.get(pos..) else { break };
        let Some((head, _)) = rest.split_first_chunk::<8>() else {
            out.cut = true;
            break;
        };
        let (size, kind) = head.split_at(4);
        let size = u32::from_be_bytes(size.try_into().unwrap_or([0; 4]));
        let available = rest.len() as u64;
        let (header, total) = match size {
            0 => (8u64, available),
            1 => match rest.get(8..16).and_then(|b| <[u8; 8]>::try_from(b).ok()) {
                Some(big) => (16, u64::from_be_bytes(big)),
                None => {
                    out.cut = true;
                    break;
                }
            },
            n => (8, u64::from(n)),
        };
        if total < header {
            out.bad = true;
            break;
        }
        let shown = total.min(available);
        let cut_here = total > available;
        let (Ok(header_len), Ok(end)) = (usize::try_from(header), usize::try_from(shown)) else {
            out.bad = true;
            break;
        };
        let body = rest.get(header_len..end).unwrap_or_default();
        match kind {
            b"moof" if !cut_here => {
                if out.moofs.len() == MAX_FRAGMENTS {
                    out.too_many = true;
                    break;
                }
                out.moofs.push((pos, body));
            }
            b"mdat" => {
                let start = pos as u64 + header;
                out.mdats.push((start, start + body.len() as u64));
            }
            b"emsg" if !cut_here => out.emsg += 1,
            _ => {}
        }
        if cut_here {
            out.cut = true;
            break;
        }
        pos += end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::{bx, bx64};

    #[test]
    fn finds_the_boxes_and_where_their_data_is() {
        let mut data = bx(b"styp", b"msdh\0\0\0\0");
        let moof_at = data.len();
        data.extend(bx(b"moof", &[1, 2, 3]));
        data.extend(bx(b"emsg", &[0; 12]));
        data.extend(bx64(b"mdat", &[9; 20]));
        data.extend(bx(b"free", &[]));
        let found = layout(&data);
        assert_eq!(found.moofs, vec![(moof_at, &[1u8, 2, 3][..])]);
        assert_eq!(found.emsg, 1);
        let at = (moof_at + 11 + 20 + 16) as u64;
        assert_eq!(found.mdats, vec![(at, at + 20)]);
        assert!(!found.cut && !found.bad && !found.too_many);
    }

    #[test]
    fn a_size_of_zero_runs_to_the_end_and_a_cut_box_is_flagged() {
        let mut data = bx(b"moof", &[0; 4]);
        data.extend([0, 0, 0, 0, b'm', b'd', b'a', b't', 1, 2, 3]);
        let found = layout(&data);
        assert_eq!(found.mdats.first().map(|m| m.1 - m.0), Some(3));
        assert!(!found.cut);
        // A 4 GiB mdat declared over 5 bytes, then a header that ends early.
        let mut data = bx(b"moof", &[0; 4]);
        data.extend([0xFF, 0xFF, 0xFF, 0xFF, b'm', b'd', b'a', b't', 1, 2, 3, 4, 5]);
        let found = layout(&data);
        assert_eq!(found.mdats.first().map(|m| m.1 - m.0), Some(5));
        assert!(found.cut);
        assert!(layout(&[0, 0, 0]).cut);
        // A cut moof is not offered.
        let long = bx(b"moof", &[0; 100]);
        let found = layout(&long[..50]);
        assert!(found.moofs.is_empty() && found.cut);
    }

    #[test]
    fn an_impossible_size_stops_the_walk() {
        let mut data = bx(b"moof", &[0; 4]);
        data.extend([0, 0, 0, 4, b'f', b'r', b'e', b'e']);
        data.extend(bx(b"moof", &[0; 4]));
        let found = layout(&data);
        assert!(found.bad);
        assert_eq!(found.moofs.len(), 1);
    }
}
