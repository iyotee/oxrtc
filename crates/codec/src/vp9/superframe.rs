//! The VP9 superframe index (specification Annex B): how several frames, usually
//! a hidden alternate reference and a shown frame, travel as one packet.
//!
//! A superframe ends with an index. Its first and last bytes are the same
//! marker `0b110fffs s...`: the top three bits are `110`, bits 3 and 4 are the
//! width in bytes of each size minus one, bits 0 to 2 the number of frames minus
//! one. Between the two markers are the frame sizes, little-endian. A packet whose
//! last byte is not such a marker, or whose first marker byte is not found where
//! the width and count say, is **one frame**, not an error: a frame's last byte
//! can be anything.

use crate::webvideo::VideoError;

/// A superframe holds at most this many frames (the marker's 3 bits).
pub const MAX_FRAMES: usize = 8;

/// A packet split into its frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split<'a> {
    /// The frames, in decoding order, none empty.
    pub frames: Vec<&'a [u8]>,
    /// The bytes of the index (0 when the packet is a single frame).
    pub index_len: usize,
}

impl Split<'_> {
    /// Whether the packet carried an index.
    pub fn is_superframe(&self) -> bool {
        self.index_len > 0
    }
}

/// Splits `data` into its frames. Without an index the packet is one frame. With
/// one, the sizes must fit before it and none may be zero; bytes between the last
/// frame and the index are ignored, as libvpx ignores them.
pub fn split(data: &[u8]) -> Result<Split<'_>, VideoError> {
    let whole = || Split { frames: if data.is_empty() { Vec::new() } else { vec![data] }, index_len: 0 };
    let Some(&marker) = data.last() else {
        return Ok(whole());
    };
    if marker & 0xE0 != 0xC0 {
        return Ok(whole());
    }
    let count = usize::from(marker & 0x07) + 1;
    let width = usize::from((marker >> 3) & 0x03) + 1;
    let index_len = 2 + width * count;
    let Some(start) = data.len().checked_sub(index_len) else {
        return Ok(whole());
    };
    if data.get(start) != Some(&marker) {
        return Ok(whole());
    }
    let sizes = data.get(start + 1..data.len() - 1).ok_or(VideoError::Truncated)?;
    let mut frames = Vec::with_capacity(count);
    let mut at = 0usize;
    for entry in sizes.chunks_exact(width) {
        let size = entry.iter().rev().fold(0usize, |acc, &b| (acc << 8) | usize::from(b));
        if size == 0 {
            return Err(VideoError::Invalid("VP9 superframe with an empty frame"));
        }
        let end = at
            .checked_add(size)
            .filter(|&e| e <= start)
            .ok_or(VideoError::Invalid("VP9 superframe sizes run past the index"))?;
        frames.push(data.get(at..end).ok_or(VideoError::Truncated)?);
        at = end;
    }
    Ok(Split { frames, index_len })
}

/// Builds a superframe from frames: the frames, then the index with the narrowest
/// size width that holds the largest. At most [`MAX_FRAMES`], none empty.
pub fn build(frames: &[&[u8]]) -> Result<Vec<u8>, VideoError> {
    if frames.is_empty() || frames.len() > MAX_FRAMES || frames.iter().any(|f| f.is_empty()) {
        return Err(VideoError::Invalid("a VP9 superframe holds 1 to 8 non-empty frames"));
    }
    let largest = frames.iter().map(|f| f.len()).max().unwrap_or(0);
    let width = match largest {
        0..=0xFF => 1usize,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    };
    if width == 4 && largest > u32::MAX as usize {
        return Err(VideoError::Invalid("VP9 frame larger than 4 GiB"));
    }
    let marker = 0xC0 | (((width - 1) as u8) << 3) | ((frames.len() - 1) as u8);
    let mut out: Vec<u8> = frames.iter().flat_map(|f| f.iter().copied()).collect();
    out.push(marker);
    for frame in frames {
        out.extend_from_slice(&(frame.len() as u32).to_le_bytes().iter().copied().take(width).collect::<Vec<u8>>());
    }
    out.push(marker);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_without_an_index_is_one_frame() {
        let split = split(&[0x82, 0x49, 0x83, 0x42]).expect("split");
        assert_eq!((split.frames.len(), split.index_len, split.is_superframe()), (1, 0, false));
        assert_eq!(super::split(&[]).expect("empty").frames.len(), 0);
    }

    #[test]
    fn a_marker_in_the_last_byte_alone_is_still_one_frame() {
        // Ends with a marker byte whose twin is not where the index would start.
        let data = [1, 2, 3, 4, 5, 6, 0xC1];
        assert_eq!(split(&data).expect("split").frames, vec![&data[..]]);
        assert_eq!(split(&[0xC0]).expect("one byte").frames.len(), 1);
    }

    #[test]
    fn two_frames_with_one_byte_sizes() {
        // marker 0b110_00_001: one-byte sizes, two frames.
        let data = [1, 2, 3, 4, 5, 0xC1, 3, 2, 0xC1];
        let split = split(&data).expect("split");
        assert_eq!(split.frames, vec![&[1u8, 2, 3][..], &[4u8, 5][..]]);
        assert_eq!((split.index_len, split.is_superframe()), (4, true));
    }

    #[test]
    fn sizes_are_little_endian() {
        let mut data = vec![7u8; 0x102];
        data.extend_from_slice(&[0xC8, 0x02, 0x01, 0xC8]); // 0b110_01_000: two-byte sizes, one frame: 0x0102
        let split = split(&data).expect("split");
        assert_eq!(split.frames.len(), 1);
        assert_eq!(split.frames.first().map(|f| f.len()), Some(0x102));
    }

    #[test]
    fn sizes_that_run_past_the_index_or_are_zero_are_refused() {
        assert!(matches!(split(&[1, 2, 0xC1, 9, 9, 0xC1]), Err(VideoError::Invalid(_))));
        assert!(matches!(split(&[1, 2, 0xC1, 2, 0, 0xC1]), Err(VideoError::Invalid(_))));
    }

    #[test]
    fn bytes_between_the_last_frame_and_the_index_are_ignored() {
        let split = split(&[1, 2, 9, 9, 0xC0, 2, 0xC0]).expect("split");
        assert_eq!(split.frames, vec![&[1u8, 2][..]]);
    }

    #[test]
    fn built_superframes_split_back_whatever_the_widths() {
        let big = vec![3u8; 70_000];
        let small = [1u8, 2, 3];
        for frames in [vec![&small[..]], vec![&small[..], &small[..]], vec![&big[..], &small[..]]] {
            let built = build(&frames).expect("build");
            let split = split(&built).expect("split");
            assert_eq!(split.frames, frames);
            assert_eq!(split.frames.iter().map(|f| f.len()).sum::<usize>() + split.index_len, built.len());
        }
        assert!(build(&[]).is_err());
        assert!(build(&[&[]]).is_err());
        assert!(build(&[&small[..]; 9]).is_err());
    }
}
