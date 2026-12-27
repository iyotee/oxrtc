//! The OBU layer of AV1 (specification section 5.3, "OBU syntax"): the header,
//! the optional extension, the optional `leb128` size, and the cutting of a
//! stream into OBUs and temporal units.
//!
//! An OBU is a header byte (forbidden bit, a 4-bit type, extension flag,
//! has-size flag, one reserved bit), an optional extension byte (temporal id, 3
//! bits; spatial id, 2 bits), an optional `leb128` size and the payload. A
//! stream in the "low-overhead" format (section 5, what `av1C` and MP4 carry)
//! has the size in every OBU; an RTP payload strips it and the last OBU of a
//! buffer may lack it, in which case it runs to the end of the buffer.

use crate::webvideo::VideoError;

/// `OBU_SEQUENCE_HEADER`.
pub const SEQUENCE_HEADER: u8 = 1;
/// `OBU_TEMPORAL_DELIMITER`.
pub const TEMPORAL_DELIMITER: u8 = 2;
/// `OBU_FRAME_HEADER`.
pub const FRAME_HEADER: u8 = 3;
/// `OBU_TILE_GROUP`.
pub const TILE_GROUP: u8 = 4;
/// `OBU_METADATA`.
pub const METADATA: u8 = 5;
/// `OBU_FRAME`: a frame header and its first tile group in one OBU.
pub const FRAME: u8 = 6;
/// `OBU_REDUNDANT_FRAME_HEADER`.
pub const REDUNDANT_FRAME_HEADER: u8 = 7;
/// `OBU_TILE_LIST`.
pub const TILE_LIST: u8 = 8;
/// `OBU_PADDING`.
pub const PADDING: u8 = 15;

/// The most OBUs read from one temporal unit: more is refused, which bounds the
/// work and the memory a hostile buffer of one-byte OBUs can ask for.
pub const MAX_OBUS: usize = 256;

/// The longest `leb128` (specification 4.10.5): eight bytes.
const MAX_LEB128_BYTES: usize = 8;

/// Reads a `leb128`: the value (at most 32 bits, what the standard allows) and
/// the bytes it took.
pub fn read_leb128(data: &[u8]) -> Result<(u32, usize), VideoError> {
    let mut value = 0u64;
    for (i, &byte) in data.iter().take(MAX_LEB128_BYTES).enumerate() {
        value |= u64::from(byte & 0x7F) << (i * 7);
        if byte & 0x80 == 0 {
            return u32::try_from(value)
                .map(|v| (v, i + 1))
                .map_err(|_| VideoError::Invalid("AV1 leb128 beyond 32 bits"));
        }
    }
    if data.len() >= MAX_LEB128_BYTES {
        Err(VideoError::Invalid("AV1 leb128 longer than eight bytes"))
    } else {
        Err(VideoError::Truncated)
    }
}

/// Writes `value` as a `leb128`, with the fewest bytes.
pub fn write_leb128(mut value: u32, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7F) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// One OBU, borrowed from the buffer it was read in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Obu<'a> {
    /// `obu_type`.
    pub kind: u8,
    /// Whether the header has the extension byte (`obu_extension_flag`).
    pub extension: bool,
    /// `temporal_id` (0 without an extension).
    pub temporal_id: u8,
    /// `spatial_id` (0 without an extension).
    pub spatial_id: u8,
    /// `obu_has_size_field`.
    pub has_size_field: bool,
    /// Where the OBU starts in the buffer.
    pub offset: usize,
    /// The whole OBU: header, extension, size and payload.
    pub raw: &'a [u8],
    /// The payload.
    pub payload: &'a [u8],
}

impl Obu<'_> {
    /// The OBU with a size field (the form `av1C` and an MP4 sample need): the
    /// same bytes when it already has one, else the header with the flag set and
    /// the payload's length inserted.
    pub fn sized(&self) -> Vec<u8> {
        if self.has_size_field {
            return self.raw.to_vec();
        }
        let header_len = 1 + usize::from(self.extension);
        let mut out = Vec::with_capacity(self.raw.len() + 5);
        out.extend(self.raw.iter().take(header_len).copied());
        if let Some(first) = out.first_mut() {
            *first |= 0x02;
        }
        write_leb128(u32::try_from(self.payload.len()).unwrap_or(u32::MAX), &mut out);
        out.extend_from_slice(self.payload);
        out
    }
}

/// Reads the OBU at the start of `data`; `offset` is where `data` starts in the
/// buffer the caller walks.
pub fn read_obu(data: &[u8], offset: usize) -> Result<Obu<'_>, VideoError> {
    let &first = data.first().ok_or(VideoError::Truncated)?;
    if first & 0x80 != 0 {
        return Err(VideoError::Invalid("AV1 OBU with the forbidden bit set"));
    }
    let extension = first & 0x04 != 0;
    let has_size_field = first & 0x02 != 0;
    let (temporal_id, spatial_id) = if extension {
        let &ext = data.get(1).ok_or(VideoError::Truncated)?;
        (ext >> 5, (ext >> 3) & 0x03)
    } else {
        (0, 0)
    };
    let header_len = 1 + usize::from(extension);
    let (payload_start, payload_len) = if has_size_field {
        let (size, n) = read_leb128(data.get(header_len..).ok_or(VideoError::Truncated)?)?;
        (header_len + n, size as usize)
    } else {
        (header_len, data.len().saturating_sub(header_len))
    };
    let end = payload_start.checked_add(payload_len).filter(|&e| e <= data.len()).ok_or(VideoError::Truncated)?;
    Ok(Obu {
        kind: (first >> 3) & 0x0F,
        extension,
        temporal_id,
        spatial_id,
        has_size_field,
        offset,
        raw: data.get(..end).ok_or(VideoError::Truncated)?,
        payload: data.get(payload_start..end).ok_or(VideoError::Truncated)?,
    })
}

/// Reads every OBU of `data`, at most [`MAX_OBUS`].
pub fn parse_obus(data: &[u8]) -> Result<Vec<Obu<'_>>, VideoError> {
    let mut obus = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        if obus.len() == MAX_OBUS {
            return Err(VideoError::Invalid("more than 256 AV1 OBUs in a temporal unit"));
        }
        let obu = read_obu(data.get(at..).ok_or(VideoError::Truncated)?, at)?;
        at += obu.raw.len();
        obus.push(obu);
    }
    Ok(obus)
}

/// Cuts a stream at its temporal delimiters. The pieces are consecutive slices
/// that add up to `data`: each starts with a temporal delimiter, except a first
/// one when the data starts mid-unit. A unit of more than [`MAX_OBUS`] OBUs is
/// refused.
pub fn split_temporal_units(data: &[u8]) -> Result<Vec<&[u8]>, VideoError> {
    let mut units = Vec::new();
    let (mut start, mut at, mut count) = (0usize, 0usize, 0usize);
    while at < data.len() {
        let obu = read_obu(data.get(at..).ok_or(VideoError::Truncated)?, at)?;
        if obu.kind == TEMPORAL_DELIMITER && at > start {
            units.push(data.get(start..at).ok_or(VideoError::Truncated)?);
            (start, count) = (at, 0);
        }
        count += 1;
        if count > MAX_OBUS {
            return Err(VideoError::Invalid("more than 256 AV1 OBUs in a temporal unit"));
        }
        at += obu.raw.len();
    }
    if start < data.len() {
        units.push(data.get(start..).ok_or(VideoError::Truncated)?);
    }
    Ok(units)
}
