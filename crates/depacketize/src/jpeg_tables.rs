//! One quantization table where RFC 2435 has two.
//!
//! The first packet of a Motion JPEG picture carries its tables (`Q` of 128 or
//! more): luminance, then chrominance, so `Length` is 128 for 8-bit tables.
//! FFmpeg 8's muxer sends `Length` 64 - the luminance table alone - when the
//! encoder used one table for both (what `-c:v mjpeg` does by default), and
//! its own demuxer reads that as "the chrominance table is the same". retina's
//! depacketizer, which cameras' pictures go through, does not: it answers
//! `Qtable too small` to every picture, so a publisher that is FFmpeg sent
//! nothing a reader could see. go2rtc's and MediaMTX's readers of the same
//! stream are measured in D233.

/// The payload of a first RTP/JPEG packet with its second table written out
/// (a copy of the first), or `None` when the packet needs no change: not a
/// first packet, no tables in band, or already two.
pub(crate) fn with_both_tables(payload: &[u8]) -> Option<Vec<u8>> {
    let offset = u32::from_be_bytes([0, *payload.get(1)?, *payload.get(2)?, *payload.get(3)?]);
    let (kind, q) = (*payload.get(4)?, *payload.get(5)?);
    if offset != 0 || q < 128 {
        return None;
    }
    // The restart-marker header (types 64 to 127) precedes the table header.
    let header = if kind > 63 { 12 } else { 8 };
    let &[_, precision, high, low] = payload.get(header..header + 4)? else { return None };
    let length = usize::from(u16::from_be_bytes([high, low]));
    let size = |bit: u8| if precision & bit != 0 { 128 } else { 64 };
    let (first, second) = (size(1), size(2));
    if length != first || first != second {
        return None;
    }
    let tables = header + 4;
    let table = payload.get(tables..tables + first)?;
    let mut out = Vec::with_capacity(payload.len() + first);
    out.extend_from_slice(payload.get(..tables)?);
    out.extend_from_slice(table);
    out.extend_from_slice(table);
    out.extend_from_slice(payload.get(tables + first..)?);
    let length = u16::try_from(first * 2).ok()?.to_be_bytes();
    *out.get_mut(header + 2)? = length[0];
    *out.get_mut(header + 3)? = length[1];
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_packet(kind: u8, q: u8, precision: u8, length: u16, tables: usize, scan: usize) -> Vec<u8> {
        let mut p = vec![0, 0, 0, 0, kind, q, 40, 30];
        if kind > 63 {
            p.extend([0, 5, 0xff, 0xff]);
        }
        p.extend([0, precision]);
        p.extend(length.to_be_bytes());
        p.extend((0..tables).map(|i| u8::try_from(i % 251).unwrap_or(0)));
        p.extend(std::iter::repeat_n(0xAA, scan));
        p
    }

    #[test]
    fn a_single_8_bit_table_is_written_twice() {
        let fixed = with_both_tables(&first_packet(1, 255, 0, 64, 64, 10)).unwrap();
        assert_eq!(fixed.len(), 8 + 4 + 128 + 10);
        assert_eq!(u16::from_be_bytes([fixed[10], fixed[11]]), 128);
        assert_eq!(fixed[12..76], fixed[76..140]);
        assert!(fixed[140..].iter().all(|&b| b == 0xAA));
        // With the restart header in front, the table header is four bytes later.
        let fixed = with_both_tables(&first_packet(65, 255, 0, 64, 64, 3)).unwrap();
        assert_eq!(u16::from_be_bytes([fixed[14], fixed[15]]), 128);
        assert_eq!(fixed.len(), 12 + 4 + 128 + 3);
    }

    #[test]
    fn what_is_complete_or_not_a_first_packet_is_left_alone() {
        assert!(with_both_tables(&first_packet(1, 255, 0, 128, 128, 10)).is_none(), "two tables already");
        assert!(with_both_tables(&first_packet(1, 80, 0, 0, 0, 10)).is_none(), "tables not in band");
        let mut later = first_packet(1, 255, 0, 64, 64, 10);
        later[3] = 9;
        assert!(with_both_tables(&later).is_none(), "not the first fragment");
        assert!(with_both_tables(&first_packet(1, 255, 0, 64, 10, 0)).is_none(), "a table cut short");
        assert!(
            with_both_tables(&first_packet(1, 255, 0b01, 128, 128, 10)).is_none(),
            "a 16-bit and an 8-bit table differ"
        );
        assert!(with_both_tables(&[]).is_none() && with_both_tables(&[0; 7]).is_none());
    }
}
