//! CAVLC (ITU-T H.264, 9.2) for what a slate's predicted macroblock codes: the
//! Intra16x16 DC block and the 2 x 2 chroma DC blocks, with up to four
//! non-zero levels.
//!
//! A macroblock of four flat quadrants (see `dc.rs`) has non-zero luma levels
//! only at the scan positions 0, 1, 2 and 4, and its chroma blocks have four
//! positions in all, so the tables here are the rows of Table 9-5 for
//! `TotalCoeff` 0 to 4, of Tables 9-7 and 9-9a for those counts with at most
//! four zeros, and of Table 9-10 for at most four zeros left. They are checked
//! against FFmpeg's decoder by `tests/h264_ffmpeg.rs`, every pattern of levels.

use super::bitwriter::BitWriter;

/// The most non-zero levels a block given to [`write_block`] may hold.
pub const MAX_COEFFS: usize = 4;

/// Which `coeff_token` table a block is read with (9.2.1). The neighbours of a
/// slate's macroblock hold either no AC coefficient or, `I_PCM`, sixteen, so
/// `nC` is 0 or at least 8 and no other table is ever read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    /// The Intra16x16 DC block with no `I_PCM` neighbour (`nC` 0).
    Luma,
    /// The same beside an `I_PCM` neighbour (`nC` 8 or 16): six bits, fixed.
    LumaBesidePcm,
    /// The 2 x 2 chroma DC block (`nC` = -1).
    ChromaDc,
}

/// A variable length code: the bits and how many.
type Code = (u32, u32);

/// `coeff_token` of `total` levels of which `ones` are trailing ones
/// (Table 9-5). `None` for a count this writer does not have.
fn coeff_token(table: Table, total: usize, ones: usize) -> Option<Code> {
    const LUMA: [[Code; 4]; 5] = [
        [(1, 1), (0, 0), (0, 0), (0, 0)],
        [(5, 6), (1, 2), (0, 0), (0, 0)],
        [(7, 8), (4, 6), (1, 3), (0, 0)],
        [(7, 9), (6, 8), (5, 7), (3, 5)],
        [(7, 10), (6, 9), (5, 8), (3, 6)],
    ];
    const CHROMA: [[Code; 4]; 5] = [
        [(1, 2), (0, 0), (0, 0), (0, 0)],
        [(7, 6), (1, 1), (0, 0), (0, 0)],
        [(4, 6), (6, 6), (1, 3), (0, 0)],
        [(3, 6), (3, 7), (2, 7), (5, 6)],
        [(2, 6), (3, 8), (2, 8), (0, 7)],
    ];
    if total > MAX_COEFFS || ones > total.min(3) {
        return None;
    }
    match table {
        Table::Luma => LUMA.get(total)?.get(ones).copied(),
        Table::ChromaDc => CHROMA.get(total)?.get(ones).copied(),
        Table::LumaBesidePcm => {
            let code = if total == 0 { 3 } else { u32::try_from((total - 1) << 2 | ones).ok()? };
            Some((code, 6))
        }
    }
}

/// `total_zeros` of a 4 x 4 block with `total` levels (Table 9-7), up to four.
fn total_zeros_luma(total: usize, zeros: usize) -> Option<Code> {
    const TABLE: [[Code; 5]; 4] = [
        [(1, 1), (3, 3), (2, 3), (3, 4), (2, 4)],
        [(7, 3), (6, 3), (5, 3), (4, 3), (3, 3)],
        [(5, 4), (7, 3), (6, 3), (5, 3), (4, 4)],
        [(3, 5), (7, 3), (5, 4), (4, 4), (6, 3)],
    ];
    TABLE.get(total.checked_sub(1)?)?.get(zeros).copied()
}

/// `total_zeros` of a 2 x 2 chroma DC block with `total` levels (Table 9-9a).
fn total_zeros_chroma(total: usize, zeros: usize) -> Option<Code> {
    const TABLE: [&[Code]; 3] = [&[(1, 1), (1, 2), (1, 3), (0, 3)], &[(1, 1), (1, 2), (0, 2)], &[(1, 1), (0, 1)]];
    TABLE.get(total.checked_sub(1)?)?.get(zeros).copied()
}

/// `run_before` with `left` zeros still to place (Table 9-10), up to four.
fn run_before(left: usize, run: usize) -> Option<Code> {
    const TABLE: [&[Code]; 4] = [
        &[(1, 1), (0, 1)],
        &[(1, 1), (1, 2), (0, 2)],
        &[(3, 2), (2, 2), (1, 2), (0, 2)],
        &[(3, 2), (2, 2), (1, 2), (1, 3), (0, 3)],
    ];
    TABLE.get(left.checked_sub(1)?)?.get(run).copied()
}

/// One block of `levels` in scan order: sixteen of a 4 x 4 block, four of a
/// 2 x 2 chroma DC block. `false`, with the writer's contents then unusable,
/// for a block outside what the tables here cover (more than [`MAX_COEFFS`]
/// levels, more than four zeros below the last one).
#[must_use]
pub fn write_block(w: &mut BitWriter, table: Table, levels: &[i32]) -> bool {
    // The non-zero levels and their positions, from the highest frequency down.
    let mut found = [(0usize, 0i32); MAX_COEFFS];
    let mut total = 0;
    for (at, &level) in levels.iter().enumerate().rev().filter(|(_, l)| **l != 0) {
        let Some(slot) = found.get_mut(total) else { return false };
        *slot = (at, level);
        total += 1;
    }
    let found = found.get(..total).unwrap_or_default();
    let ones = found.iter().take(3).take_while(|(_, level)| level.unsigned_abs() == 1).count();
    let Some((code, length)) = coeff_token(table, total, ones) else { return false };
    w.bits(code, length);
    let Some(&(highest, _)) = found.first() else { return true };
    for (_, level) in found.iter().take(ones) {
        w.bit(*level < 0);
    }
    // suffixLength starts at 0: it starts at 1 only beyond ten levels (9.2.2).
    let mut suffix_length = 0;
    for (n, &(_, level)) in found.iter().enumerate().skip(ones) {
        let magnitude = level.unsigned_abs();
        let mut code = 2 * (magnitude - 1) + u32::from(level < 0);
        // The first level that is no trailing one cannot be 1 or -1 when fewer than three precede it.
        if n == ones && ones < 3 {
            code = code.saturating_sub(2);
        }
        if !write_level(w, code, suffix_length) {
            return false;
        }
        suffix_length = suffix_length.max(1);
        if magnitude > 3 << (suffix_length - 1) && suffix_length < 6 {
            suffix_length += 1;
        }
    }
    let mut left = highest + 1 - total;
    if total < levels.len() {
        let zeros = match table {
            Table::ChromaDc => total_zeros_chroma(total, left),
            Table::Luma | Table::LumaBesidePcm => total_zeros_luma(total, left),
        };
        let Some((code, length)) = zeros else { return false };
        w.bits(code, length);
    }
    for pair in found.windows(2) {
        let (Some(&(above, _)), Some(&(below, _))) = (pair.first(), pair.get(1)) else { break };
        if left == 0 {
            break;
        }
        let run = above - below - 1;
        let Some((code, length)) = run_before(left, run) else { return false };
        w.bits(code, length);
        left = left.saturating_sub(run);
    }
    true
}

/// `level_prefix` and `level_suffix` of a level code (9.2.2.1). A level beyond
/// the 12-bit escape is refused: the profiles a slate declares have no longer one.
fn write_level(w: &mut BitWriter, code: u32, suffix_length: u32) -> bool {
    let escape = if suffix_length == 0 { 30 } else { 15 << suffix_length };
    let (prefix, suffix, suffix_bits) = if code >= escape {
        (15, code - escape, 12)
    } else if suffix_length > 0 {
        (code >> suffix_length, code & ((1 << suffix_length) - 1), suffix_length)
    } else if code < 14 {
        (code, 0, 0)
    } else {
        (14, code - 14, 4)
    };
    if suffix >= 1 << 12 {
        return false;
    }
    for _ in 0..prefix {
        w.bit(false);
    }
    w.bit(true);
    w.bits(suffix, suffix_bits);
    true
}

#[cfg(test)]
#[path = "cavlc_tests.rs"]
mod tests;
