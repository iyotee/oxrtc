use super::*;

#[derive(Debug, PartialEq, Eq, Clone)]
enum Got {
    Nal(Vec<u8>),
    Skipped(usize),
    Oversized,
}

/// Everything the scanner makes of `data` fed in pieces of `step` bytes.
fn scan(data: &[u8], step: usize, max_nal: usize) -> (Vec<Got>, usize) {
    let mut scanner = NalScanner::new(max_nal);
    let mut got = Vec::new();
    let mut peak = 0;
    for piece in data.chunks(step.max(1)) {
        scanner.feed(piece);
        while let Some(item) = scanner.next() {
            got.push(match item {
                Scan::Nal(n) => Got::Nal(n.to_vec()),
                Scan::Skipped(n) => Got::Skipped(n),
                Scan::Oversized(..) => Got::Oversized,
            });
        }
        peak = peak.max(scanner.held());
    }
    if let Some(last) = scanner.finish() {
        got.push(Got::Nal(last.to_vec()));
    }
    (got, peak)
}

fn nal(bytes: &[u8]) -> Got {
    Got::Nal(bytes.to_vec())
}

#[test]
fn units_are_cut_at_three_and_four_byte_start_codes_and_lose_their_trailing_zeros() {
    let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 0, 0, 1, 0x65, 9, 9];
    let (got, _) = scan(&data, data.len(), 1 << 20);
    assert_eq!(got, vec![nal(&[0x67, 1, 2]), nal(&[0x68, 3]), nal(&[0x65, 9, 9])]);
}

#[test]
fn the_cut_never_changes_what_is_found() {
    let mut data = vec![7, 7, 0, 0, 1, 0x09, 0xf0];
    for n in 0..40u8 {
        data.extend_from_slice(&[0, 0, 0, 1, 0x41, n, 0, 0, 3, 0, 1, 255]);
        data.extend_from_slice(&[0, 0, 1, 0x06, n]);
    }
    let (whole, _) = scan(&data, data.len(), 1 << 20);
    for step in 1..=17 {
        assert_eq!(scan(&data, step, 1 << 20).0, whole, "pieces of {step}");
    }
    assert_eq!(whole.first(), Some(&Got::Skipped(2)));
    assert_eq!(whole.iter().filter(|g| matches!(g, Got::Nal(_))).count(), 1 + 80);
}

#[test]
fn a_clean_start_with_zeros_in_front_skips_nothing_and_garbage_is_counted_once() {
    let (got, _) = scan(&[0, 0, 0, 0, 0, 1, 0x67, 5], 3, 64);
    assert_eq!(got, vec![nal(&[0x67, 5])]);
    for step in 1..12 {
        let (got, _) = scan(&[9, 8, 0, 7, 0, 0, 0, 1, 0x67, 5], step, 64);
        assert_eq!(got, vec![Got::Skipped(4), nal(&[0x67, 5])], "pieces of {step}");
    }
}

#[test]
fn a_unit_over_the_bound_is_thrown_away_whole_and_the_next_one_is_found() {
    let mut data = vec![0, 0, 1, 0x65];
    data.extend(std::iter::repeat_n(0xAB, 1000));
    data.extend_from_slice(&[0, 0, 1, 0x41, 1]);
    for step in [1, 7, 64, 5000] {
        let (got, peak) = scan(&data, step, 100);
        assert_eq!(got, vec![Got::Oversized, nal(&[0x41, 1])], "pieces of {step}");
        assert!(peak <= 100 + step, "held {peak} with pieces of {step}");
    }
}

#[test]
fn the_unit_open_at_the_end_is_given_by_finish_and_not_before() {
    let mut scanner = NalScanner::new(64);
    scanner.feed(&[0, 0, 1, 0x65, 1, 2, 0, 0]);
    assert!(scanner.next().is_none());
    assert_eq!(scanner.finish(), Some(&[0x65, 1, 2][..]));
    assert_eq!(scanner.finish(), None);
}

#[test]
fn no_start_code_in_a_long_run_holds_two_bytes() {
    let mut scanner = NalScanner::new(64);
    for _ in 0..100 {
        scanner.feed(&[1; 1000]);
        while scanner.next().is_some() {}
        assert!(scanner.held() <= 2);
    }
    assert!(scanner.lead_total() >= 99_000);
}

#[test]
fn the_search_for_a_code_agrees_with_the_naive_one_on_every_short_input() {
    for len in 0..9 {
        for bits in 0..(3u32.pow(len)) {
            let mut v = Vec::new();
            let mut x = bits;
            for _ in 0..len {
                v.push([0u8, 1, 2][(x % 3) as usize]);
                x /= 3;
            }
            for from in 0..=v.len() {
                let naive = (from..v.len().saturating_sub(2)).find(|&i| v[i..i + 3] == [0, 0, 1]);
                assert_eq!(find_start_code(&v, from), naive, "{v:?} from {from}");
            }
        }
    }
}

#[test]
fn the_head_of_the_open_unit_is_seen_before_it_ends() {
    let mut scanner = NalScanner::new(1000);
    scanner.feed(&[0, 0, 0, 1, 0x65, 0x88]);
    while scanner.next().is_some() {}
    assert_eq!(scanner.peek(3), None, "two bytes are not three");
    scanner.feed(&[7, 8]);
    while scanner.next().is_some() {}
    assert_eq!(scanner.peek(3), Some(&[0x65, 0x88, 7][..]));
    assert_eq!(scanner.peek(4), Some(&[0x65, 0x88, 7, 8][..]));
    let mut before_start = NalScanner::new(1000);
    before_start.feed(&[9, 9, 9, 9]);
    while before_start.next().is_some() {}
    assert_eq!(before_start.peek(1), None);
}
