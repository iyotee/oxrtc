//! The decoder configuration records of an FLV sequence header: `avcC` (ISO/IEC
//! 14496-15, 5.3.3.1) and `hvcC` (8.3.3.1), read as far as oxrtc needs: the
//! length of a NAL's prefix and the first parameter sets.

use bytes::Bytes;

/// What a sequence header says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Bytes of a NAL's length prefix in the frames: 1 to 4.
    pub nal_length_size: u8,
    /// The video parameter set (H.265 only).
    pub vps: Option<Bytes>,
    /// The first sequence parameter set.
    pub sps: Bytes,
    /// The first picture parameter set.
    pub pps: Bytes,
}

/// Why a record is not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RecordError {
    /// It ends inside a field.
    #[error("the record ends inside a field")]
    Truncated,
    /// The version byte is not 1.
    #[error("record version is not 1")]
    Version,
    /// No sequence parameter set, or no picture parameter set.
    #[error("no sequence or picture parameter set")]
    MissingSet,
}

struct Reader<'a> {
    whole: &'a Bytes,
    at: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> Result<u8, RecordError> {
        let byte = *self.whole.get(self.at).ok_or(RecordError::Truncated)?;
        self.at += 1;
        Ok(byte)
    }

    fn u16(&mut self) -> Result<u16, RecordError> {
        Ok(u16::from_be_bytes([self.u8()?, self.u8()?]))
    }

    /// A set of `u16` length and that many bytes, as a slice of the record.
    fn set(&mut self) -> Result<Bytes, RecordError> {
        let len = usize::from(self.u16()?);
        let end = self.at.checked_add(len).ok_or(RecordError::Truncated)?;
        if end > self.whole.len() {
            return Err(RecordError::Truncated);
        }
        let set = self.whole.slice(self.at..end);
        self.at = end;
        Ok(set)
    }

    fn skip(&mut self, count: usize) -> Result<(), RecordError> {
        let end = self.at.checked_add(count).filter(|end| *end <= self.whole.len()).ok_or(RecordError::Truncated)?;
        self.at = end;
        Ok(())
    }
}

/// The prefix size the two low bits name: ISO 14496-15 allows 1, 2 and 4, the
/// Chinese CDNs also send 3.
fn length_size(minus_one: u8) -> u8 {
    (minus_one & 3) + 1
}

/// Reads an `avcC` record. Sets after the first of each kind are ignored: a
/// stream that changes its picture size sends a new sequence header.
pub fn parse_avcc(record: &Bytes) -> Result<Record, RecordError> {
    let mut r = Reader { whole: record, at: 0 };
    if r.u8()? != 1 {
        return Err(RecordError::Version);
    }
    r.skip(3)?; // profile, compatibility, level
    let nal_length_size = length_size(r.u8()?);
    let sps_count = r.u8()? & 0x1F;
    let mut sps = None;
    for _ in 0..sps_count {
        let set = r.set()?;
        if sps.is_none() && !set.is_empty() {
            sps = Some(set);
        }
    }
    let pps_count = r.u8()?;
    let mut pps = None;
    for _ in 0..pps_count {
        let set = r.set()?;
        if pps.is_none() && !set.is_empty() {
            pps = Some(set);
        }
    }
    match (sps, pps) {
        (Some(sps), Some(pps)) => Ok(Record { nal_length_size, vps: None, sps, pps }),
        _ => Err(RecordError::MissingSet),
    }
}

/// Reads an `hvcC` record.
pub fn parse_hvcc(record: &Bytes) -> Result<Record, RecordError> {
    let mut r = Reader { whole: record, at: 0 };
    if r.u8()? != 1 {
        return Err(RecordError::Version);
    }
    r.skip(20)?; // profile, tier, level, constraint flags, chroma and bit depth, frame rate
    let nal_length_size = length_size(r.u8()?);
    let arrays = r.u8()?;
    let (mut vps, mut sps, mut pps) = (None, None, None);
    for _ in 0..arrays {
        let kind = r.u8()? & 0x3F;
        let count = r.u16()?;
        for _ in 0..count {
            let set = r.set()?;
            if set.is_empty() {
                continue;
            }
            let slot = match kind {
                32 => &mut vps,
                33 => &mut sps,
                34 => &mut pps,
                _ => continue,
            };
            if slot.is_none() {
                *slot = Some(set);
            }
        }
    }
    match (vps, sps, pps) {
        (vps @ Some(_), Some(sps), Some(pps)) => Ok(Record { nal_length_size, vps, sps, pps }),
        _ => Err(RecordError::MissingSet),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn avcc(prefix: u8, sps: &[&[u8]], pps: &[&[u8]]) -> Bytes {
        let mut v = vec![1, 0x64, 0, 0x1F, 0xFC | (prefix - 1), 0xE0 | sps.len() as u8];
        for s in sps {
            v.extend((s.len() as u16).to_be_bytes());
            v.extend(*s);
        }
        v.push(pps.len() as u8);
        for p in pps {
            v.extend((p.len() as u16).to_be_bytes());
            v.extend(*p);
        }
        Bytes::from(v)
    }

    #[test]
    fn avcc_gives_the_prefix_size_and_the_first_sets() {
        let record = avcc(4, &[&[0x67, 1, 2], &[0x67, 9]], &[&[0x68, 3]]);
        let parsed = parse_avcc(&record).unwrap();
        assert_eq!(parsed.nal_length_size, 4);
        assert_eq!(&parsed.sps[..], &[0x67, 1, 2]);
        assert_eq!(&parsed.pps[..], &[0x68, 3]);
        // A slice of the record, not a copy.
        assert!(record.as_ptr_range().contains(&parsed.sps.as_ptr()));
        for prefix in 1..=4 {
            assert_eq!(parse_avcc(&avcc(prefix, &[&[0x67]], &[&[0x68]])).unwrap().nal_length_size, prefix);
        }
    }

    #[test]
    fn avcc_refuses_what_is_cut_or_empty() {
        let good = avcc(4, &[&[0x67, 1, 2]], &[&[0x68, 3]]);
        for cut in 0..good.len() {
            assert!(parse_avcc(&good.slice(..cut)).is_err(), "cut at {cut}");
        }
        assert_eq!(parse_avcc(&avcc(4, &[], &[&[0x68]])), Err(RecordError::MissingSet));
        assert_eq!(parse_avcc(&avcc(4, &[&[0x67]], &[])), Err(RecordError::MissingSet));
        assert_eq!(parse_avcc(&avcc(4, &[&[]], &[&[0x68]])), Err(RecordError::MissingSet));
        let mut wrong = good.to_vec();
        wrong[0] = 2;
        assert_eq!(parse_avcc(&Bytes::from(wrong)), Err(RecordError::Version));
    }

    fn hvcc(arrays: &[(u8, &[&[u8]])]) -> Bytes {
        let mut v = vec![1];
        v.extend([0u8; 20]);
        v.push(0xFC | 3);
        v.push(arrays.len() as u8);
        for (kind, sets) in arrays {
            v.push(0x80 | kind);
            v.extend((sets.len() as u16).to_be_bytes());
            for s in *sets {
                v.extend((s.len() as u16).to_be_bytes());
                v.extend(*s);
            }
        }
        Bytes::from(v)
    }

    #[test]
    fn hvcc_gives_the_three_sets_in_any_order() {
        let record = hvcc(&[(34, &[&[0x44, 1]]), (32, &[&[0x40, 1]]), (33, &[&[0x42, 1]]), (39, &[&[0x4E, 1]])]);
        let parsed = parse_hvcc(&record).unwrap();
        assert_eq!(parsed.nal_length_size, 4);
        assert_eq!(parsed.vps.as_deref(), Some(&[0x40, 1][..]));
        assert_eq!(&parsed.sps[..], &[0x42, 1]);
        assert_eq!(&parsed.pps[..], &[0x44, 1]);
    }

    #[test]
    fn hvcc_refuses_a_missing_set_and_every_cut() {
        assert_eq!(parse_hvcc(&hvcc(&[(33, &[&[0x42]]), (34, &[&[0x44]])])), Err(RecordError::MissingSet));
        let good = hvcc(&[(32, &[&[0x40, 1]]), (33, &[&[0x42, 1]]), (34, &[&[0x44, 1]])]);
        for cut in 0..good.len() {
            assert!(parse_hvcc(&good.slice(..cut)).is_err(), "cut at {cut}");
        }
    }
}
