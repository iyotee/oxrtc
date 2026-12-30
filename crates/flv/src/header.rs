//! The 9-byte FLV file header and the 11-byte tag header.

use crate::error::FlvError;

/// Bytes of the file header: the signature, the version, the flags and the
/// data offset.
pub const FILE_HEADER_LEN: usize = 9;
/// Bytes of a tag header.
pub const TAG_HEADER_LEN: usize = 11;
/// Bytes of the `PreviousTagSize` that precedes every tag.
pub const PREVIOUS_SIZE_LEN: usize = 4;

/// What the file header says. The flags are a hint, not a promise: Reolink
/// cameras send none, so a clear flag proves nothing and a set one is
/// believed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHeader {
    /// The audio flag.
    pub audio: bool,
    /// The video flag.
    pub video: bool,
    /// Where the first tag's `PreviousTagSize0` starts: 9 unless the header
    /// is longer.
    pub data_offset: u32,
}

impl FileHeader {
    /// Reads the header. A data offset over `max_offset` is refused: it is the
    /// number of bytes the reader would then have to skip.
    pub fn parse(bytes: &[u8; FILE_HEADER_LEN], max_offset: u32) -> Result<Self, FlvError> {
        let [f, l, v, _version, flags, o0, o1, o2, o3] = *bytes;
        if [f, l, v] != *b"FLV" {
            return Err(FlvError::BadSignature);
        }
        let data_offset = u32::from_be_bytes([o0, o1, o2, o3]);
        if data_offset < FILE_HEADER_LEN as u32 {
            return Err(FlvError::BadHeader("a data offset under 9"));
        }
        if data_offset > max_offset {
            return Err(FlvError::BadHeader("a data offset over the limit"));
        }
        Ok(Self { audio: flags & 0x04 != 0, video: flags & 0x01 != 0, data_offset })
    }
}

/// What an FLV tag's type byte names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagKind {
    /// 8: an audio tag.
    Audio,
    /// 9: a video tag.
    Video,
    /// 18: a script data tag (`onMetaData`).
    Script,
}

impl TagKind {
    /// The kind of a type byte, with the filter bit (an encrypted tag)
    /// cleared by the caller.
    pub fn of(byte: u8) -> Option<Self> {
        match byte {
            8 => Some(Self::Audio),
            9 => Some(Self::Video),
            18 => Some(Self::Script),
            _ => None,
        }
    }
}

/// The header of one tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagHeader {
    /// The type byte as sent, filter bit included.
    pub tag_type: u8,
    /// Bytes of the body.
    pub size: u32,
    /// The timestamp in milliseconds: 24 bits and the extended byte.
    pub timestamp: u32,
}

impl TagHeader {
    /// Reads the 11 bytes. The stream id (always 0) is not kept.
    pub fn parse(bytes: &[u8; TAG_HEADER_LEN]) -> Self {
        let [tag_type, s0, s1, s2, t0, t1, t2, ext, ..] = *bytes;
        Self { tag_type, size: u32::from_be_bytes([0, s0, s1, s2]), timestamp: u32::from_be_bytes([ext, t0, t1, t2]) }
    }

    /// Whether the filter bit is set: the body is encrypted, which nothing
    /// here reads.
    pub fn filtered(&self) -> bool {
        self.tag_type & 0x20 != 0
    }

    /// The kind of tag, when it is one this reader knows.
    pub fn kind(&self) -> Option<TagKind> {
        TagKind::of(self.tag_type & 0x1F)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(flags: u8, offset: u32) -> [u8; 9] {
        let o = offset.to_be_bytes();
        [b'F', b'L', b'V', 1, flags, o[0], o[1], o[2], o[3]]
    }

    #[test]
    fn reads_the_flags_and_the_offset() {
        let parsed = FileHeader::parse(&header(0b101, 9), 64).unwrap();
        assert_eq!(parsed, FileHeader { audio: true, video: true, data_offset: 9 });
        let none = FileHeader::parse(&header(0, 9), 64).unwrap();
        assert!(!none.audio && !none.video);
    }

    #[test]
    fn refuses_a_wrong_signature_and_an_offset_out_of_range() {
        let mut bad = header(5, 9);
        bad[0] = b'X';
        assert_eq!(FileHeader::parse(&bad, 64), Err(FlvError::BadSignature));
        assert!(matches!(FileHeader::parse(&header(5, 8), 64), Err(FlvError::BadHeader(_))));
        assert!(matches!(FileHeader::parse(&header(5, 65), 64), Err(FlvError::BadHeader(_))));
        assert!(FileHeader::parse(&header(5, 64), 64).is_ok());
    }

    #[test]
    fn a_tag_header_carries_the_extended_timestamp_byte() {
        let bytes = [9, 0x01, 0x02, 0x03, 0xAA, 0xBB, 0xCC, 0x12, 0, 0, 0];
        let tag = TagHeader::parse(&bytes);
        assert_eq!(tag.size, 0x010203);
        assert_eq!(tag.timestamp, 0x12AA_BBCC);
        assert_eq!(tag.kind(), Some(TagKind::Video));
        assert!(!tag.filtered());
        let encrypted = TagHeader::parse(&[0x29, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
        assert!(encrypted.filtered());
        assert_eq!(encrypted.kind(), Some(TagKind::Video));
        assert_eq!(TagHeader::parse(&[7; 11]).kind(), None);
    }
}
