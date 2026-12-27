//! The start codes `00 00 01 xx` of MPEG-4 Part 2 and MPEG-1/2 video: one
//! scanner, so that the two parsers cannot disagree about where a header begins.

/// The first start code at or after `from`: the offset of its `00 00 01` and the
/// code byte that follows. Total: a `from` past the end finds nothing.
pub(crate) fn find(data: &[u8], from: usize) -> Option<(usize, u8)> {
    let tail = data.get(from..)?;
    tail.windows(4).position(|w| w.starts_with(&[0, 0, 1])).and_then(|i| {
        let code = *tail.get(i + 3)?;
        Some((from + i, code))
    })
}

/// Every start code of `data`, in order, as `(offset, code)`. The iterator ends
/// with the input: each step moves forward by at least one byte.
pub(crate) fn all(data: &[u8]) -> impl Iterator<Item = (usize, u8)> + '_ {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        let (pos, code) = find(data, at)?;
        at = pos + 1;
        Some((pos, code))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_codes_and_ignores_a_cut_one() {
        let data = [9, 0, 0, 1, 0xB3, 5, 0, 0, 1, 0xB8, 0, 0, 1];
        assert_eq!(all(&data).collect::<Vec<_>>(), vec![(1, 0xB3), (6, 0xB8)]);
        assert_eq!(find(&data, 100), None);
        assert_eq!(find(&[], 0), None);
    }
}
