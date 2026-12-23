//! SMPTE ST 336 KLV (key, length, value) triplets, as MISB ST 0601 (UAS
//! Datalink) and RFC 6597 carry them (MPG2).
//!
//! A gateway moves KLV, it does not interpret it: the parser checks the 16-byte
//! universal label's prefix, reads the BER length (short form, or long form up
//! to 4 bytes) and bounds the value at [`MAX_VALUE`]. The one thing it looks
//! into is ST 0601's trailing checksum (a running 16-bit sum), which it validates and counts and never
//! uses as a reason to drop a packet.

/// The first four bytes of every SMPTE universal label.
pub const UL_PREFIX: [u8; 4] = [0x06, 0x0E, 0x2B, 0x34];
/// The longest value read.
pub const MAX_VALUE: usize = 64 * 1024;
/// The most packets one [`scan`] reports.
pub const MAX_PACKETS: usize = 4096;
/// A universal label's length.
pub const KEY_LEN: usize = 16;

/// Why a triplet was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KlvError {
    /// The data ends before the triplet does.
    #[error("the data ends early")]
    Truncated,
    /// The key does not start with the SMPTE label prefix.
    #[error("not a SMPTE universal label")]
    BadKey,
    /// An indefinite, over-long or reserved BER length.
    #[error("a BER length this reader does not take")]
    BadLength,
    /// A value longer than [`MAX_VALUE`].
    #[error("a value over 64 KiB")]
    TooLong,
}

/// A KLV triplet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet<'a> {
    /// The 16-byte universal label.
    pub key: [u8; KEY_LEN],
    /// The value.
    pub value: &'a [u8],
    /// The whole triplet, key through value.
    pub raw: &'a [u8],
}

/// ST 0601's local set key, bytes 0 to 15, with the version byte (7) masked.
const UAS_LOCAL_SET: [u8; KEY_LEN] =
    [0x06, 0x0E, 0x2B, 0x34, 0x02, 0x0B, 0x01, 0x00, 0x0E, 0x01, 0x03, 0x01, 0x01, 0x00, 0x00, 0x00];

impl Packet<'_> {
    /// The name of the label, for those the interface knows.
    pub fn name(&self) -> Option<&'static str> {
        key_name(&self.key)
    }

    /// For an ST 0601 local set: whether its trailing checksum item (tag 1, length 2)
    /// agrees with the running sum of the rest. `None` for another label or a set that
    /// does not end with a checksum item.
    pub fn checksum(&self) -> Option<bool> {
        if !is_uas_local_set(&self.key) {
            return None;
        }
        let (body, tail) = self.raw.split_at(self.raw.len().checked_sub(2)?);
        let [item, length] = *body.get(body.len().checked_sub(2)?..)?.first_chunk::<2>()?;
        if item != 1 || length != 2 {
            return None;
        }
        let stated = u16::from_be_bytes(*tail.first_chunk::<2>()?);
        Some(running_sum(body) == stated)
    }
}

fn is_uas_local_set(key: &[u8; KEY_LEN]) -> bool {
    key.iter().zip(UAS_LOCAL_SET.iter()).enumerate().all(|(i, (a, b))| i == 7 || a == b)
}

/// The name of a universal label this crate knows.
pub fn key_name(key: &[u8; KEY_LEN]) -> Option<&'static str> {
    is_uas_local_set(key).then_some("UAS Datalink Local Set (MISB ST 0601)")
}

/// ST 0601's checksum: a running 16-bit sum in which each byte is added to the
/// high half at even positions and to the low half at odd ones (despite the plan's
/// first name for it, it is not a CRC).
fn running_sum(data: &[u8]) -> u16 {
    data.iter()
        .enumerate()
        .fold(0u16, |sum, (i, &byte)| sum.wrapping_add(if i % 2 == 0 { u16::from(byte) << 8 } else { u16::from(byte) }))
}

/// Reads the triplet at the start of `data`.
pub fn parse_packet(data: &[u8]) -> Result<Packet<'_>, KlvError> {
    let key = *data.first_chunk::<KEY_LEN>().ok_or_else(|| {
        if data.len() >= UL_PREFIX.len() && !data.starts_with(&UL_PREFIX) {
            KlvError::BadKey
        } else {
            KlvError::Truncated
        }
    })?;
    if !key.starts_with(&UL_PREFIX) {
        return Err(KlvError::BadKey);
    }
    let first = *data.get(KEY_LEN).ok_or(KlvError::Truncated)?;
    let (length, header) = if first < 0x80 {
        (usize::from(first), KEY_LEN + 1)
    } else {
        let count = usize::from(first & 0x7F);
        if first == 0x80 || count > 4 {
            return Err(KlvError::BadLength);
        }
        let bytes = data.get(KEY_LEN + 1..KEY_LEN + 1 + count).ok_or(KlvError::Truncated)?;
        (bytes.iter().fold(0usize, |acc, b| (acc << 8) | usize::from(*b)), KEY_LEN + 1 + count)
    };
    if length > MAX_VALUE {
        return Err(KlvError::TooLong);
    }
    let end = header + length;
    let raw = data.get(..end).ok_or(KlvError::Truncated)?;
    Ok(Packet { key, value: raw.get(header..).unwrap_or(&[]), raw })
}

/// What a scan counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// Triplets read.
    pub packets: u64,
    /// Runs of bytes skipped because no label started there.
    pub bad_key: u64,
    /// Labels whose BER length was refused or whose value was too long.
    pub bad_length: u64,
    /// ST 0601 sets whose checksum agreed.
    pub checksum_ok: u64,
    /// ST 0601 sets whose checksum did not (the packet is kept).
    pub checksum_bad: u64,
}

/// The triplets of a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan<'a> {
    /// The triplets, in order, at most [`MAX_PACKETS`].
    pub packets: Vec<Packet<'a>>,
    /// What was counted on the way.
    pub counters: Counters,
    /// How much of the input was used: the rest is the start of a triplet that is cut.
    pub consumed: usize,
}

/// Reads every whole triplet of `data`. Bytes that start no label are skipped up
/// to the next label prefix and counted; a cut last triplet is left unconsumed.
pub fn scan(data: &[u8]) -> Scan<'_> {
    let mut packets = Vec::new();
    let mut counters = Counters::default();
    let mut at = 0usize;
    while packets.len() < MAX_PACKETS {
        let Some(tail) = data.get(at..).filter(|t| !t.is_empty()) else { break };
        match parse_packet(tail) {
            Ok(packet) => {
                counters.packets += 1;
                match packet.checksum() {
                    Some(true) => counters.checksum_ok += 1,
                    Some(false) => counters.checksum_bad += 1,
                    None => {}
                }
                at += packet.raw.len();
                packets.push(packet);
            }
            Err(KlvError::Truncated) => break,
            Err(error) => {
                if error == KlvError::BadKey {
                    counters.bad_key += 1;
                } else {
                    counters.bad_length += 1;
                }
                // Past this byte, to the next place a label could start.
                let next = tail.get(1..).and_then(|t| t.windows(4).position(|w| w == UL_PREFIX));
                match next {
                    Some(offset) => at += 1 + offset,
                    None => {
                        at = data.len();
                        break;
                    }
                }
            }
        }
    }
    Scan { packets, counters, consumed: at }
}

#[cfg(test)]
mod tests;
