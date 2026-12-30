//! The NAL length prefix of an FLV frame, normalised to the core's four bytes.

use bytes::{BufMut, Bytes, BytesMut};
use oxrtc_core::frame::validate_avcc;

/// The frame with each NAL prefixed on four bytes, and checked: a frame whose
/// lengths do not add up, or that holds an empty NAL, is `None`. A frame that
/// already has four-byte prefixes is the same bytes, not a copy.
pub(crate) fn four_byte_prefixes(data: Bytes, prefix: u8) -> Option<Bytes> {
    let data = if prefix == 4 { data } else { rewrite(&data, usize::from(prefix))? };
    validate_avcc(&data).ok()?;
    Some(data)
}

fn rewrite(data: &[u8], prefix: usize) -> Option<Bytes> {
    if !(1..=3).contains(&prefix) {
        return None;
    }
    let mut out = BytesMut::new();
    let mut rest = data;
    while !rest.is_empty() {
        let (head, tail) = rest.split_at_checked(prefix)?;
        let len = head.iter().fold(0usize, |len, byte| (len << 8) | usize::from(*byte));
        let (nal, after) = tail.split_at_checked(len)?;
        out.put_u32(u32::try_from(len).ok()?);
        out.extend_from_slice(nal);
        rest = after;
    }
    Some(out.freeze())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_byte_prefixes_are_kept_without_a_copy() {
        let frame = Bytes::from_static(&[0, 0, 0, 2, 0x65, 1, 0, 0, 0, 1, 0x41]);
        let same = four_byte_prefixes(frame.clone(), 4).unwrap();
        assert_eq!(same.as_ptr(), frame.as_ptr());
    }

    #[test]
    fn shorter_prefixes_are_widened() {
        let two = Bytes::from_static(&[0, 2, 0x65, 1, 0, 1, 0x41]);
        assert_eq!(&four_byte_prefixes(two, 2).unwrap()[..], &[0, 0, 0, 2, 0x65, 1, 0, 0, 0, 1, 0x41]);
        let one = Bytes::from_static(&[1, 0x41]);
        assert_eq!(&four_byte_prefixes(one, 1).unwrap()[..], &[0, 0, 0, 1, 0x41]);
        let three = Bytes::from_static(&[0, 0, 1, 0x41]);
        assert_eq!(&four_byte_prefixes(three, 3).unwrap()[..], &[0, 0, 0, 1, 0x41]);
    }

    #[test]
    fn a_frame_that_does_not_add_up_is_refused() {
        for (frame, prefix) in [
            (&[0u8, 0, 0, 5, 1][..], 4),  // longer than it says
            (&[0, 0, 0, 1, 1, 9][..], 4), // trailing byte
            (&[0, 0, 0, 0][..], 4),       // an empty NAL
            (&[0, 5, 1][..], 2),          // longer than it says
            (&[0, 0][..], 2),             // an empty NAL
            (&[1][..], 1),                // prefix with no NAL
            (&[][..], 4),                 // nothing
            (&[0, 0, 0, 1, 1][..], 5),    // no such prefix size
        ] {
            assert!(four_byte_prefixes(Bytes::copy_from_slice(frame), prefix).is_none(), "{frame:?} / {prefix}");
        }
    }
}
