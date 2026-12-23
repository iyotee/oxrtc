//! CAVLC (ITU-T H.264, 9.2) for the one thing a slate's flat macroblock
//! codes: a DC block holding no coefficient, or one at index 0.
//!
//! A flat macroblock predicts its colour from its neighbours (DC prediction)
//! and corrects the difference with a single DC level: luma through the
//! Intra16x16 DC block, chroma through the 2 x 2 chroma DC block. With the
//! quantisers of `params.rs` (QP 28 luma, QP'c 22 chroma) a level of `n` moves
//! every sample by exactly `n` (8.5.10 and 8.5.11 worked out in `picture.rs`).
//!
//! The coefficient tables here are the rows of Table 9-5 for `TotalCoeff` 0 and
//! 1 and Table 9-7 / 9-9 for `total_zeros` 0, checked against FFmpeg's decoder
//! by the tests of `picture.rs`.

use super::bitwriter::BitWriter;

/// Which `coeff_token` table a block is read with (9.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Table {
    /// The Intra16x16 DC block, with `nC` from the neighbours' coefficients.
    Luma(u32),
    /// The 2 x 2 chroma DC block (`nC` = -1).
    ChromaDc,
}

/// `coeff_token` for `TotalCoeff` 0 or 1 (`TrailingOnes` 0 or 1): the code
/// and its length in bits.
fn coeff_token(table: Table, total: u32, trailing_ones: u32) -> (u32, u32) {
    match (table, total, trailing_ones) {
        (Table::Luma(0..=1), 0, _) => (0b1, 1),
        (Table::Luma(0..=1), _, 0) => (0b000101, 6),
        (Table::Luma(0..=1), _, _) => (0b01, 2),
        (Table::Luma(2..=3), 0, _) => (0b11, 2),
        (Table::Luma(2..=3), _, 0) => (0b001011, 6),
        (Table::Luma(2..=3), _, _) => (0b10, 2),
        (Table::Luma(4..=7), 0, _) => (0b1111, 4),
        (Table::Luma(4..=7), _, 0) => (0b001111, 6),
        (Table::Luma(4..=7), _, _) => (0b1110, 4),
        (Table::Luma(_), 0, _) => (0b000011, 6),
        (Table::Luma(_), _, 0) => (0b000000, 6),
        (Table::Luma(_), _, _) => (0b000001, 6),
        (Table::ChromaDc, 0, _) => (0b01, 2),
        (Table::ChromaDc, _, 0) => (0b000111, 6),
        (Table::ChromaDc, _, _) => (0b1, 1),
    }
}

/// `nC` for a block whose left and top neighbours hold `left` and `top`
/// coefficients (`None`: the neighbour is outside the picture), 9.2.1.
pub fn nc(left: Option<u32>, top: Option<u32>) -> u32 {
    match (left, top) {
        (Some(a), Some(b)) => (a + b + 1) >> 1,
        (Some(n), None) | (None, Some(n)) => n,
        (None, None) => 0,
    }
}

/// One DC block: `level` at index 0 and nothing else (zero: an empty block).
/// A level of 1 or -1 is a trailing one (a sign bit); a larger one is coded
/// with `suffixLength` 0 (9.2.2.1): the prefix is unary, 14 and 15 carry a 4
/// and a 12 bit suffix. Then `total_zeros` = 0 (a single bit, `1`, in both the
/// 4 x 4 and the 2 x 2 table).
pub fn write_dc_block(w: &mut BitWriter, table: Table, level: i32) {
    let total = u32::from(level != 0);
    let trailing_ones = u32::from(level.abs() == 1);
    let (code, length) = coeff_token(table, total, trailing_ones);
    w.bits(code, length);
    if level == 0 {
        return;
    }
    if trailing_ones == 1 {
        w.bit(level < 0);
    } else {
        // Decoding adds 2 to the code of the first level that is not a
        // trailing one when fewer than 3 trailing ones precede it.
        let magnitude = level.unsigned_abs();
        let code = (2 * (magnitude - 1) + u32::from(level < 0)).saturating_sub(2);
        write_level_code(w, code);
    }
    w.bit(true); // total_zeros = 0
}

/// `level_prefix` and `level_suffix` of a level code at `suffixLength` 0.
fn write_level_code(w: &mut BitWriter, code: u32) {
    let (prefix, suffix, suffix_bits) = match code {
        0..=13 => (code, 0, 0),
        14..=29 => (14, code - 14, 4),
        _ => (15, (code - 30).min(0xFFF), 12),
    };
    for _ in 0..prefix {
        w.bit(false);
    }
    w.bit(true);
    w.bits(suffix, suffix_bits);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bits_of(table: Table, level: i32) -> String {
        let mut w = BitWriter::new();
        write_dc_block(&mut w, table, level);
        let length = w.bit_len();
        let bytes = w.finish();
        bytes.iter().map(|b| format!("{b:08b}")).collect::<String>().chars().take(length).collect()
    }

    #[test]
    fn an_empty_block_is_its_token_alone() {
        assert_eq!(bits_of(Table::Luma(0), 0), "1");
        assert_eq!(bits_of(Table::Luma(2), 0), "11");
        assert_eq!(bits_of(Table::Luma(5), 0), "1111");
        assert_eq!(bits_of(Table::Luma(8), 0), "000011");
        assert_eq!(bits_of(Table::Luma(16), 0), "000011");
        assert_eq!(bits_of(Table::ChromaDc, 0), "01");
    }

    #[test]
    fn a_trailing_one_is_a_token_a_sign_and_total_zeros() {
        assert_eq!(bits_of(Table::Luma(0), 1), "01"[..].to_owned() + "0" + "1");
        assert_eq!(bits_of(Table::Luma(0), -1), "01".to_owned() + "1" + "1");
        assert_eq!(bits_of(Table::ChromaDc, 1), "1".to_owned() + "0" + "1");
        assert_eq!(bits_of(Table::Luma(9), -1), "000001".to_owned() + "1" + "1");
    }

    #[test]
    fn a_larger_level_is_prefix_suffix_and_total_zeros() {
        // Level 2: code 0, prefix 0. Level -2: code 1, prefix 1.
        assert_eq!(bits_of(Table::Luma(0), 2), "000101".to_owned() + "1" + "1");
        assert_eq!(bits_of(Table::Luma(0), -2), "000101".to_owned() + "01" + "1");
        // Level 16: code 28: prefix 14 and a 4-bit suffix 14.
        assert_eq!(bits_of(Table::Luma(0), 16), "000101".to_owned() + &"0".repeat(14) + "1" + "1110" + "1");
        // Level 40: code 76: prefix 15 and a 12-bit suffix 46.
        assert_eq!(bits_of(Table::Luma(0), 40), "000101".to_owned() + &"0".repeat(15) + "1" + "000000101110" + "1");
    }

    #[test]
    fn neighbours_average_as_the_standard_says() {
        assert_eq!(nc(None, None), 0);
        assert_eq!(nc(Some(16), None), 16);
        assert_eq!(nc(None, Some(16)), 16);
        assert_eq!(nc(Some(16), Some(0)), 8);
        assert_eq!(nc(Some(0), Some(0)), 0);
        assert_eq!(nc(Some(16), Some(16)), 16);
    }
}
