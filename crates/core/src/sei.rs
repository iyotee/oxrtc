//! The one thing the readers of bare H.264 and H.265 want from an SEI: whether
//! it says that a decoder can start here (a recovery point, payload type 6,
//! H.264 D.1.8 and H.265 D.2.8, written the same way). A stream that refreshes
//! its pictures a stripe at a time has no IDR picture, and this is where it is
//! joined.

use crate::bits::rbsp;

/// Whether an SEI's body (the NAL unit after its header, as on the wire) holds a
/// recovery point message. The sizes of the messages count the bytes without
/// their emulation prevention ones, so those are removed first.
#[must_use]
pub fn has_recovery_point(body: &[u8]) -> bool {
    let data = rbsp(body);
    let mut at = 0usize;
    // A type or a size: every 0xFF adds 255, the byte after them ends it.
    let read = |at: &mut usize| -> Option<usize> {
        let mut total = 0usize;
        loop {
            let byte = *data.get(*at)?;
            *at += 1;
            total = total.saturating_add(usize::from(byte));
            if byte != 0xFF {
                return Some(total);
            }
        }
    };
    loop {
        let (Some(kind), Some(size)) = (read(&mut at), read(&mut at)) else { return false };
        if kind == 6 {
            return true;
        }
        at = at.saturating_add(size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_first_or_after_others_and_long_sizes() {
        assert!(has_recovery_point(&[6, 1, 0xC4, 0x80]));
        let mut body = vec![5, 0xFF, 0x2D];
        body.extend([0xAA; 300]);
        body.extend([6, 1, 0xC4, 0x80]);
        assert!(has_recovery_point(&body));
    }

    #[test]
    fn sizes_count_the_payload_without_its_emulation_prevention_bytes() {
        assert!(has_recovery_point(&[5, 4, 0, 0, 3, 0, 0x11, 6, 1, 0xC4, 0x80]));
    }

    #[test]
    fn a_body_without_one_and_a_cut_body_are_no() {
        for body in [&[][..], &[5], &[5, 0xFF], &[5, 200, 1], &[1, 1, 0, 0x80], &[0xFF; 64]] {
            assert!(!has_recovery_point(body), "{body:?}");
        }
    }
}
