use super::*;

/// The bits of one block, or `None` when the writer refuses it.
fn bits_of(table: Table, levels: &[i32]) -> Option<String> {
    let mut w = BitWriter::new();
    if !write_block(&mut w, table, levels) {
        return None;
    }
    let length = w.bit_len();
    let bytes = w.finish();
    Some(bytes.iter().map(|b| format!("{b:08b}")).collect::<String>().chars().take(length).collect())
}

/// A 16-level block holding `level` at index 0.
fn dc(level: i32) -> [i32; 16] {
    let mut levels = [0; 16];
    levels[0] = level;
    levels
}

#[test]
fn an_empty_block_is_its_token_alone() {
    assert_eq!(bits_of(Table::Luma, &dc(0)).unwrap(), "1");
    assert_eq!(bits_of(Table::LumaBesidePcm, &dc(0)).unwrap(), "000011");
    assert_eq!(bits_of(Table::ChromaDc, &[0; 4]).unwrap(), "01");
}

#[test]
fn a_trailing_one_is_a_token_a_sign_and_total_zeros() {
    assert_eq!(bits_of(Table::Luma, &dc(1)).unwrap(), ["01", "0", "1"].concat());
    assert_eq!(bits_of(Table::Luma, &dc(-1)).unwrap(), ["01", "1", "1"].concat());
    assert_eq!(bits_of(Table::ChromaDc, &[1, 0, 0, 0]).unwrap(), ["1", "0", "1"].concat());
    assert_eq!(bits_of(Table::LumaBesidePcm, &dc(-1)).unwrap(), ["000001", "1", "1"].concat());
}

#[test]
fn a_larger_level_is_prefix_suffix_and_total_zeros() {
    // Level 2: code 0, prefix 0. Level -2: code 1, prefix 1.
    assert_eq!(bits_of(Table::Luma, &dc(2)).unwrap(), ["000101", "1", "1"].concat());
    assert_eq!(bits_of(Table::Luma, &dc(-2)).unwrap(), ["000101", "01", "1"].concat());
    // Level 16: code 28: prefix 14 and a 4-bit suffix 14.
    assert_eq!(bits_of(Table::Luma, &dc(16)).unwrap(), ["000101", &"0".repeat(14), "1", "1110", "1"].concat());
    // Level 40: code 76: prefix 15 and a 12-bit suffix 46.
    assert_eq!(bits_of(Table::Luma, &dc(40)).unwrap(), ["000101", &"0".repeat(15), "1", "000000101110", "1"].concat());
}

#[test]
fn four_levels_have_a_token_signs_levels_total_zeros_and_runs() {
    // Scan positions 0, 1, 2 and 4: from the top 1, -1, 5, 9.
    let mut levels = [0; 16];
    (levels[0], levels[1], levels[2], levels[4]) = (9, 5, -1, 1);
    let token = "000000101"; // TotalCoeff 4, two trailing ones: (5, 8)
    let token = &token[1..];
    let signs = "01";
    // 5: code 8 - 2 = 6 at suffixLength 0: "0000001"; then suffixLength 2 (5 > 3).
    // 9: code 16 at suffixLength 2: prefix 4, suffix 00.
    let (five, nine) = ("0000001", "0000100");
    // total_zeros 1 with four levels: "111". run_before of the top level, one zero left: run 1: "0".
    assert_eq!(bits_of(Table::Luma, &levels).unwrap(), [token, signs, five, nine, "111", "0"].concat());
}

#[test]
fn what_the_tables_do_not_cover_is_refused_not_written() {
    assert!(bits_of(Table::Luma, &[1; 16]).is_none(), "sixteen levels");
    let mut far = [0; 16];
    far[9] = 1;
    assert!(bits_of(Table::Luma, &far).is_none(), "nine zeros below the level");
    assert!(bits_of(Table::Luma, &dc(3000)).is_none(), "beyond the escape of a Baseline stream");
    assert!(bits_of(Table::Luma, &dc(2000)).is_some());
}
