//! Annex B framing shared by H.264 and H.265: a delimiter first, the track's
//! parameter sets before a keyframe that carries none.

use bytes::Bytes;
use oxrtc_core::frame::{NalUnits, validate_avcc};

use crate::TsError;

pub(super) const START_CODE: [u8; 4] = [0, 0, 0, 1];

/// An H.264 or H.265 frame in Annex B: a delimiter first unless it has one,
/// the track's parameter sets before a keyframe that carries none of them.
pub(super) fn annex_b(
    data: &[u8],
    keyframe: bool,
    sets: &[Bytes],
    delimiter: &[u8],
    kind: impl Fn(&[u8]) -> Option<u8>,
    delimiter_type: u8,
    set_types: &[u8],
) -> Result<Vec<u8>, TsError> {
    validate_avcc(data).map_err(|_| TsError::BadFrame("NAL units whose length prefixes do not add up"))?;
    let mut out = Vec::with_capacity(data.len() + 64);
    let mut units = NalUnits::new(data).peekable();
    if units.peek().and_then(|nal| kind(nal)) != Some(delimiter_type) {
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(delimiter);
    }
    let has_sets = NalUnits::new(data).any(|nal| kind(nal).is_some_and(|t| set_types.contains(&t)));
    let mut sets_written = !keyframe || has_sets;
    for nal in units {
        // After the frame's own delimiter, if it has one, before anything else.
        if !sets_written && kind(nal) != Some(delimiter_type) {
            for set in sets.iter().filter(|s| !s.is_empty()) {
                out.extend_from_slice(&START_CODE);
                out.extend_from_slice(set);
            }
            sets_written = true;
        }
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(nal);
    }
    Ok(out)
}
