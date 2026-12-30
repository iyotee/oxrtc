//! The tests' own lossy network (`common/impair.rs`) does what it counts: a
//! proof that leans on it is only as good as these numbers.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[allow(dead_code, missing_docs)]
#[path = "common/impair.rs"]
mod impair;

use std::net::SocketAddr;

use impair::{Counted, Faults, Impaired};

const SENT: u64 = 20_000;

/// The numbers that came out for the numbers given in, in order.
fn run(faults: Faults, seed: u64) -> (Vec<u64>, Counted) {
    let to: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let mut net = Impaired::new(faults, seed);
    let mut out = Vec::new();
    for n in 0..SENT {
        for (bytes, _) in net.pass(&n.to_be_bytes(), to) {
            out.push(u64::from_be_bytes(bytes.try_into().unwrap()));
        }
    }
    (out, net.counted)
}

fn missing(out: &[u64]) -> Vec<u64> {
    let got: std::collections::HashSet<u64> = out.iter().copied().collect();
    (0..SENT).filter(|n| !got.contains(n)).collect()
}

#[test]
fn every_datagram_is_delivered_or_counted_as_lost() {
    let faults = Faults { loss: 5, burst: 1, late: 3, twice: 1 };
    let (out, counted) = run(faults, 7);
    assert_eq!(counted.seen, SENT);
    // One datagram at most is still held when the input ends.
    let gone = missing(&out).len() as u64;
    assert!(gone == counted.lost || gone == counted.lost + 1, "{gone} missing, {counted:?}");
    assert!((800..1200).contains(&counted.lost), "5 %: {counted:?}");
    assert!((400..800).contains(&counted.late), "3 %: {counted:?}");
    assert!((100..300).contains(&counted.twice), "1 %: {counted:?}");
    let distinct = out.iter().collect::<std::collections::HashSet<_>>().len() as u64;
    assert_eq!(out.len() as u64 - distinct, counted.twice);
    assert!(out.windows(2).any(|w| w[1] < w[0]), "nothing was reordered");
    assert_eq!(run(faults, 7), (out.clone(), counted), "the same seed, the same network");
    assert_ne!(run(faults, 8).0, out);
}

#[test]
fn a_burst_keeps_the_rate_and_loses_in_a_row() {
    let (out, counted) = run(Faults { loss: 5, burst: 4, ..Faults::default() }, 3);
    assert!((700..1300).contains(&counted.lost), "5 % in bursts of 4: {counted:?}");
    let gone = missing(&out);
    let in_runs = gone.windows(2).filter(|w| w[1] == w[0] + 1).count();
    assert!(in_runs * 3 >= gone.len() * 2, "{in_runs} of {} follow another", gone.len());
}

#[test]
fn a_network_with_no_fault_changes_nothing() {
    let (out, counted) = run(Faults::default(), 0);
    assert_eq!(out, (0..SENT).collect::<Vec<_>>());
    assert_eq!(counted, Counted { seen: SENT, ..Counted::default() });
}
