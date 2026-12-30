//! What a segment is, told from its bytes: the extension of its URI and the
//! `Content-Type` of its answer are never asked (servers get both wrong).

/// The containers an HLS segment comes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// CMAF / fragmented MP4.
    Cmaf,
    /// MPEG transport stream.
    Ts,
    /// Packed audio: a bare ADTS stream, usually behind an ID3 tag.
    Packed,
    /// WebVTT subtitles.
    WebVtt,
}

/// The distance between two transport packets.
const TS_PACKET: usize = 188;

/// The top-level box types a fragmented MP4 segment or init may start with.
const BOXES: [&[u8; 4]; 9] = [b"ftyp", b"styp", b"moov", b"moof", b"sidx", b"emsg", b"prft", b"free", b"uuid"];

/// The container of `data`, or `None` when its first bytes are none of them.
pub fn sniff(data: &[u8]) -> Option<Format> {
    let text = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    if text.starts_with(b"WEBVTT") || text.starts_with(b"#") {
        return Some(Format::WebVtt);
    }
    if let Some(kind) = data.get(4..8)
        && BOXES.iter().any(|b| b.as_slice() == kind)
    {
        return Some(Format::Cmaf);
    }
    if [0, TS_PACKET, 2 * TS_PACKET].iter().all(|&at| data.get(at) == Some(&0x47)) {
        return Some(Format::Ts);
    }
    match data {
        [b'I', b'D', b'3', ..] | [0xFF, 0xF1 | 0xF9, ..] => Some(Format::Packed),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_container_is_told_by_its_first_bytes() {
        assert_eq!(sniff(b"\0\0\0\x18ftypiso6"), Some(Format::Cmaf));
        assert_eq!(sniff(b"\0\0\0\x18stypmsdh"), Some(Format::Cmaf));
        assert_eq!(sniff(b"\0\0\0\x6cmoof"), Some(Format::Cmaf));
        let mut ts = vec![0u8; 3 * TS_PACKET];
        for packet in ts.chunks_mut(TS_PACKET) {
            packet[0] = 0x47;
        }
        assert_eq!(sniff(&ts), Some(Format::Ts));
        assert_eq!(sniff(&ts[..2 * TS_PACKET]), None);
        assert_eq!(sniff(b"ID3\x04\0"), Some(Format::Packed));
        assert_eq!(sniff(&[0xFF, 0xF1, 0x50]), Some(Format::Packed));
        assert_eq!(sniff(&[0xFF, 0xF9, 0x50]), Some(Format::Packed));
        assert_eq!(sniff(b"WEBVTT\n"), Some(Format::WebVtt));
        assert_eq!(sniff(b"\xEF\xBB\xBFWEBVTT\n"), Some(Format::WebVtt));
    }

    #[test]
    fn anything_else_is_unknown() {
        for data in [&b""[..], b"G", b"<html>", b"\0\0\0\0\0\0\0\0", &[0xFF, 0xFB, 0x90, 0x00]] {
            assert_eq!(sniff(data), None, "{data:?}");
        }
    }
}
