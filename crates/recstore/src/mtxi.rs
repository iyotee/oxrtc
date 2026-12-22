//! MediaMTX's segment information box, `moov/udta/mtxi`: what lets a reader
//! tell that one segment is the next of the same run of the recorder.
//!
//! 52 bytes, as MediaMTX 1.21.3 writes it (its fixtures in `tests/` hold
//! them): a full box of version 0, the 16 bytes of the run's stream id, the
//! segment's number within the run (from 0), the decode time of its first
//! sample on the run's clock (which need not start at 0) and the wall time of
//! it, both in nanoseconds, every number big endian.

/// Size of the box, header included.
pub const MTXI_LEN: usize = 52;

/// Most of a file's start searched for the box: an init segment is a few
/// kilobytes.
pub const MAX_INIT_BYTES: usize = 4 * 1024 * 1024;

/// Most boxes looked at on one level: a hostile file cannot make the search
/// long.
const MAX_BOXES: usize = 1024;

/// What the box says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mtxi {
    /// The run of the recorder: the same for every segment of one connection to
    /// a source.
    pub stream_id: [u8; 16],
    /// Number of the segment within its run, from 0.
    pub segment_number: u64,
    /// Decode time of the segment's first sample on the run's clock, in
    /// nanoseconds.
    pub dts_ns: i64,
    /// Wall time of the segment's first sample, in nanoseconds since 1970.
    pub wall_ns: i64,
}

impl Mtxi {
    /// The whole box.
    pub fn to_box(&self) -> [u8; MTXI_LEN] {
        let mut out = [0u8; MTXI_LEN];
        let fields = (MTXI_LEN as u32)
            .to_be_bytes()
            .into_iter()
            .chain(*b"mtxi")
            .chain([0u8; 4])
            .chain(self.stream_id)
            .chain(self.segment_number.to_be_bytes())
            .chain(self.dts_ns.to_be_bytes())
            .chain(self.wall_ns.to_be_bytes());
        for (to, from) in out.iter_mut().zip(fields) {
            *to = from;
        }
        out
    }

    /// Reads a whole box: `None` for another box, another size or another
    /// version.
    pub fn parse(boxed: &[u8]) -> Option<Self> {
        let (size, rest) = boxed.split_first_chunk::<4>()?;
        let (kind, rest) = rest.split_first_chunk::<4>()?;
        if boxed.len() != MTXI_LEN || u32::from_be_bytes(*size) as usize != MTXI_LEN || kind != b"mtxi" {
            return None;
        }
        Self::parse_body(rest)
    }

    /// Reads what follows the box's size and type.
    pub fn parse_body(body: &[u8]) -> Option<Self> {
        let (version, rest) = body.split_first_chunk::<4>()?;
        let (stream_id, rest) = rest.split_first_chunk::<16>()?;
        let (segment_number, rest) = rest.split_first_chunk::<8>()?;
        let (dts_ns, rest) = rest.split_first_chunk::<8>()?;
        let (wall_ns, rest) = rest.split_first_chunk::<8>()?;
        // Version 0, no flags: another layout is another box to us.
        (*version == [0; 4] && rest.is_empty()).then(|| Self {
            stream_id: *stream_id,
            segment_number: u64::from_be_bytes(*segment_number),
            dts_ns: i64::from_be_bytes(*dts_ns),
            wall_ns: i64::from_be_bytes(*wall_ns),
        })
    }

    /// The box in the start of a segment file (`ftyp`, then `moov`):
    /// `moov/udta/mtxi`. `None` when there is none, as in a file another
    /// program wrote.
    pub fn find(file_start: &[u8]) -> Option<Self> {
        let start = file_start.get(..file_start.len().min(MAX_INIT_BYTES))?;
        let moov = child(start, b"moov")?;
        let udta = child(moov, b"udta")?;
        Self::parse_body(child(udta, b"mtxi")?)
    }
}

/// The body of the first box of type `kind` among those `boxes` holds. `None`
/// when there is none, or a box before it is cut short or malformed.
fn child<'a>(mut boxes: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    for _ in 0..MAX_BOXES {
        let (size, rest) = boxes.split_first_chunk::<4>()?;
        let (found, rest) = rest.split_first_chunk::<4>()?;
        let (body_len, rest) = match u32::from_be_bytes(*size) {
            // The size follows the type, in 64 bits.
            1 => {
                let (large, rest) = rest.split_first_chunk::<8>()?;
                (u64::from_be_bytes(*large).checked_sub(16)?, rest)
            }
            // Up to the end.
            0 => (rest.len() as u64, rest),
            size => (u64::from(size).checked_sub(8)?, rest),
        };
        let (body, rest) = rest.split_at_checked(usize::try_from(body_len).ok()?)?;
        if found == kind {
            return Some(body);
        }
        boxes = rest;
    }
    None
}

#[cfg(test)]
#[path = "mtxi_tests.rs"]
mod tests;
