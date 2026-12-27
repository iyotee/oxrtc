//! The access units of an H.264 or H.265 byte stream: which NAL unit begins a
//! new one, which are kept, which are not, and the AVCC frame they make.
//!
//! Annex B has no end of picture, so a unit is complete when the next one is
//! seen to begin (ITU-T H.264 7.4.1.2.3, H.265 7.4.2.4.4): an access unit
//! delimiter, a parameter set or a SEI after a picture's slices, or the first
//! slice of another picture (`first_mb_in_slice` 0, `first_slice_segment_in_pic_flag`
//! 1) - no more than the one NAL unit of look-ahead those rules need.

use bytes::{BufMut, Bytes, BytesMut};
use oxrtc_core::Codec;

/// The most NAL units an access unit may hold.
pub(crate) const MAX_NALS: usize = 4096;
/// The longest parameter set kept: a bigger one is not one.
pub(crate) const MAX_PARAM_BYTES: usize = 4096;
/// The SEI messages looked at for a recovery point.
const SEI_MESSAGES: usize = 8;

/// Which parameter set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ParamKind {
    Vps,
    Sps,
    Pps,
}

/// What one NAL unit is to the access unit it falls in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Not kept. `boundary`: it still tells that a new access unit begins
    /// (a prefix unit of a scalable stream, a reserved type).
    Skip { boundary: bool },
    /// The delimiter that opens an access unit: dropped from the frame.
    Aud,
    /// A parameter set: kept in the frame and remembered.
    Param(ParamKind),
    /// A SEI message: kept; one that comes ahead of the slices begins a unit.
    Sei { boundary: bool, recovery: bool },
    /// A slice: `first` of its picture; `key` when a decoder can start on it.
    Vcl { first: bool, key: bool },
}

/// Classifies a NAL unit (header included) of `codec`.
pub(crate) fn classify(codec: Codec, nal: &[u8]) -> Class {
    // A byte the unit lacks reads as zero: the verdict of the first bytes of a
    // unit (`bitstream::State::early`) is then the verdict of the whole one, and
    // trailing zeros that were not trimmed yet change nothing.
    let Some(&b0) = nal.first() else {
        return Class::Skip { boundary: false };
    };
    let b1 = nal.get(1).copied().unwrap_or(0);
    if b0 & 0x80 != 0 {
        return Class::Skip { boundary: false };
    }
    if codec == Codec::H265 {
        return classify_h265(nal, b0, b1);
    }
    match b0 & 0x1f {
        1..=4 => Class::Vcl { first: b1 & 0x80 != 0, key: false },
        5 => Class::Vcl { first: b1 & 0x80 != 0, key: true },
        6 => Class::Sei { boundary: true, recovery: has_recovery_point(nal.get(1..).unwrap_or_default()) },
        7 => Class::Param(ParamKind::Sps),
        8 => Class::Param(ParamKind::Pps),
        9 => Class::Aud,
        // Prefix, subset SPS, reserved: they open a unit and are not kept.
        14..=18 => Class::Skip { boundary: true },
        _ => Class::Skip { boundary: false },
    }
}

fn classify_h265(nal: &[u8], b0: u8, b1: u8) -> Class {
    // Only the base layer: a scalable or multiview stream's others are dropped.
    if (b0 & 1) != 0 || b1 >> 3 != 0 {
        return Class::Skip { boundary: false };
    }
    match (b0 >> 1) & 0x3f {
        t @ (0..=9 | 16..=21) => Class::Vcl { first: nal.get(2).is_some_and(|b| b & 0x80 != 0), key: t >= 16 },
        32 => Class::Param(ParamKind::Vps),
        33 => Class::Param(ParamKind::Sps),
        34 => Class::Param(ParamKind::Pps),
        35 => Class::Aud,
        39 => Class::Sei { boundary: true, recovery: has_recovery_point(nal.get(2..).unwrap_or_default()) },
        40 => Class::Sei { boundary: false, recovery: false },
        41..=44 | 48..=55 => Class::Skip { boundary: true },
        _ => Class::Skip { boundary: false },
    }
}

/// Whether a SEI's payload (after the NAL header) carries a recovery point
/// message (payload type 6, in H.264 D.1.8 and H.265 D.2.8): a stream that
/// refreshes its pictures a stripe at a time has no IDR picture, and this is
/// where it can be joined.
fn has_recovery_point(payload: &[u8]) -> bool {
    let mut at = 0;
    for _ in 0..SEI_MESSAGES {
        let read = |at: &mut usize| -> Option<usize> {
            let mut total = 0usize;
            loop {
                let byte = *payload.get(*at)?;
                *at += 1;
                total = total.checked_add(usize::from(byte))?;
                if byte != 0xff {
                    return Some(total);
                }
            }
        };
        let Some(kind) = read(&mut at) else { return false };
        let Some(size) = read(&mut at) else { return false };
        if kind == 6 {
            return true;
        }
        at = at.saturating_add(size);
        if at >= payload.len() {
            return false;
        }
    }
    false
}

/// An access unit being made.
#[derive(Debug, Default)]
pub(crate) struct Assembler {
    data: BytesMut,
    nals: usize,
    has_vcl: bool,
    key: bool,
    recovery: bool,
    field: bool,
    over: bool,
    /// The bound on the frame, in bytes.
    limit: usize,
}

/// A finished access unit.
#[derive(Debug)]
pub(crate) enum Finished {
    /// The frame, as length-prefixed NAL units.
    Unit { data: Bytes, key: bool, field: bool },
    /// It passed a bound: dropped, with its size so far.
    Over(usize),
}

impl Assembler {
    /// An assembler whose frames stay under `limit` bytes.
    pub fn new(limit: usize) -> Self {
        Self { limit: limit.max(64), ..Self::default() }
    }

    /// Bytes held.
    pub fn held(&self) -> usize {
        self.data.len()
    }

    /// Whether a NAL unit of this class begins a new access unit.
    pub fn begins(&self, class: Class) -> bool {
        self.has_vcl
            && match class {
                Class::Vcl { first, .. } => first,
                Class::Aud | Class::Param(_) => true,
                Class::Sei { boundary, .. } | Class::Skip { boundary } => boundary,
            }
    }

    /// Ends the access unit being made, if it holds a picture.
    pub fn finish(&mut self) -> Option<Finished> {
        if !self.has_vcl {
            return None;
        }
        let done = if self.over {
            Finished::Over(self.data.len().max(self.limit))
        } else {
            Finished::Unit {
                data: std::mem::take(&mut self.data).freeze(),
                key: self.key || self.recovery,
                field: self.field,
            }
        };
        let limit = self.limit;
        *self = Self { limit, ..Self::default() };
        Some(done)
    }

    /// A NAL unit was lost to a bound: the access unit it belonged to is not
    /// whole and will be dropped.
    pub fn poison(&mut self) {
        self.over = true;
        self.has_vcl = true;
        self.data.clear();
    }

    /// Adds a NAL unit of the class it was given. `field`: the slice is of a field.
    pub fn push(&mut self, nal: &[u8], class: Class, field: bool) {
        match class {
            Class::Skip { .. } | Class::Aud => return,
            Class::Vcl { key, .. } => {
                self.has_vcl = true;
                self.key |= key;
                self.field |= field;
            }
            Class::Sei { recovery, .. } => self.recovery |= recovery,
            Class::Param(_) => {}
        }
        if self.over {
            return;
        }
        if self.nals >= MAX_NALS || self.data.len() + 4 + nal.len() > self.limit {
            self.over = true;
            self.data.clear();
            return;
        }
        let len = u32::try_from(nal.len()).unwrap_or(u32::MAX);
        self.data.put_u32(len);
        self.data.put_slice(nal);
        self.nals += 1;
    }
}

#[cfg(test)]
#[path = "access_unit_tests.rs"]
mod tests;
