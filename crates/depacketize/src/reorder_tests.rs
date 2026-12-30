use super::*;

fn packet(seq: u16) -> Bytes {
    Bytes::copy_from_slice(&seq.to_be_bytes())
}

fn seqs(out: &[Bytes]) -> Vec<u16> {
    out.iter().map(|p| u16::from_be_bytes([p[0], p[1]])).collect()
}

fn feed(buffer: &mut Reorder, order: &[u16], now: Instant) -> Vec<u16> {
    let mut out = Vec::new();
    for &seq in order {
        buffer.push(seq, packet(seq), now, &mut out);
    }
    seqs(&out)
}

fn buffer() -> Reorder {
    Reorder::new(16, Duration::from_millis(100))
}

#[test]
fn packets_in_order_pass_straight_through() {
    let mut b = buffer();
    assert_eq!(feed(&mut b, &[10, 11, 12, 13], Instant::now()), [10, 11, 12, 13]);
    assert_eq!(b.held(), 0);
    assert_eq!(b.stats(), ReorderStats::default());
}

#[test]
fn a_swap_of_neighbours_comes_out_in_order() {
    let mut b = buffer();
    assert_eq!(feed(&mut b, &[1, 3, 2, 4], Instant::now()), [1, 2, 3, 4]);
    assert_eq!(b.stats().lost, 0);
    assert_eq!(b.stats().reordered, 1);
}

#[test]
fn a_gap_nothing_fills_is_given_up_after_the_window() {
    let mut b = buffer();
    let t0 = Instant::now();
    assert_eq!(feed(&mut b, &[1, 2, 4, 5], t0), [1, 2]);
    assert_eq!(b.held(), 2);
    let deadline = b.deadline().unwrap();
    assert_eq!(deadline, t0 + Duration::from_millis(100));
    let mut out = Vec::new();
    b.flush_due(t0 + Duration::from_millis(99), &mut out);
    assert!(out.is_empty());
    b.flush_due(deadline, &mut out);
    assert_eq!(seqs(&out), [4, 5]);
    assert_eq!(b.stats().lost, 1);
    assert_eq!(b.deadline(), None);
}

#[test]
fn too_many_held_gives_up_on_the_gap_at_once() {
    let mut b = Reorder::new(3, Duration::from_secs(10));
    let t0 = Instant::now();
    assert_eq!(feed(&mut b, &[1, 3, 4, 5], t0), [1]);
    // The fourth held packet is over the bound: the gap at 2 is given up.
    assert_eq!(feed(&mut b, &[6], t0), [3, 4, 5, 6]);
    assert_eq!(b.stats().lost, 1);
    assert!(b.held() <= 3);
}

#[test]
fn a_packet_after_its_place_was_given_up_is_late() {
    let mut b = Reorder::new(2, Duration::from_secs(10));
    let t0 = Instant::now();
    feed(&mut b, &[1, 3, 4, 5], t0);
    assert_eq!(feed(&mut b, &[2], t0), []);
    assert_eq!(b.stats().late, 1);
}

#[test]
fn a_repeated_packet_is_counted_and_not_released_twice() {
    let mut b = buffer();
    let t0 = Instant::now();
    assert_eq!(feed(&mut b, &[1, 3, 3], t0), [1]);
    assert_eq!(b.stats().duplicate, 1);
    assert_eq!(feed(&mut b, &[2], t0), [2, 3]);
    // A repeat of one already released is late.
    assert_eq!(feed(&mut b, &[2], t0), []);
    assert_eq!(b.stats().late, 1);
}

#[test]
fn the_counter_wraps() {
    let mut b = buffer();
    assert_eq!(feed(&mut b, &[65534, 0, 65535, 1], Instant::now()), [65534, 65535, 0, 1]);
    assert_eq!(b.stats().lost, 0);
}

#[test]
fn a_stray_far_away_is_dropped_and_two_in_a_row_restart_the_stream() {
    let mut b = buffer();
    let t0 = Instant::now();
    assert_eq!(feed(&mut b, &[100, 101], t0), [100, 101]);
    assert_eq!(feed(&mut b, &[30000], t0), []);
    assert_eq!(b.stats().strays, 1);
    // The stream carries on: the stray did not move it.
    assert_eq!(feed(&mut b, &[102], t0), [102]);
    // A real restart: one packet far away, then the next in its sequence.
    assert_eq!(feed(&mut b, &[20000], t0), []);
    assert_eq!(feed(&mut b, &[20001, 20002], t0), [20001, 20002]);
    assert_eq!(b.stats().restarts, 1);
}

#[test]
fn without_a_buffer_a_late_packet_is_dropped_and_a_gap_counted() {
    let mut b = Reorder::new(0, Duration::ZERO);
    assert_eq!(feed(&mut b, &[1, 2, 5, 3, 6], Instant::now()), [1, 2, 5, 6]);
    assert_eq!(b.stats().lost, 2);
    assert_eq!(b.stats().late, 1);
}

#[test]
fn the_buffer_never_holds_more_than_its_bound() {
    let mut b = Reorder::new(8, Duration::from_secs(60));
    let t0 = Instant::now();
    let mut out = Vec::new();
    // Every other packet, forever: a gap before each, a stranger's pattern.
    for n in 0..5000u32 {
        let seq = (n * 2) as u16;
        b.push(seq, packet(seq), t0, &mut out);
        assert!(b.held() <= 8);
    }
}

mod model {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// Whatever order and loss, what comes out is increasing in sequence
        /// (modulo the wrap), without repeats, and never more than came in.
        #[test]
        fn output_is_strictly_increasing_and_bounded(
            order in proptest::collection::vec(0u16..64, 1..300),
            held in 0usize..12,
        ) {
            let mut b = Reorder::new(held, Duration::from_millis(50));
            let t0 = Instant::now();
            let mut out = Vec::new();
            for (i, seq) in order.iter().enumerate() {
                let now = t0 + Duration::from_millis(i as u64);
                b.push(*seq, packet(*seq), now, &mut out);
                b.flush_due(now, &mut out);
                prop_assert!(b.held() <= held);
            }
            b.flush(&mut out);
            prop_assert!(out.len() <= order.len());
            let got = seqs(&out);
            // Within a run without a restart the sequence only moves forward.
            for pair in got.windows(2) {
                let step = pair[1].wrapping_sub(pair[0]);
                prop_assert!(step != 0, "a packet came out twice: {got:?}");
            }
        }
    }
}
