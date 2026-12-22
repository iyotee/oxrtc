//! What odd and hostile streams do that the first tests did not ask (found
//! in the review of TSDMX1): a first program with no PMT, a byte lost or
//! added anywhere in any packet.

use super::tests::{built, got, payload, run, run_with};
use super::*;
use crate::events::DemuxEvent as E;
use crate::testgen::{Gen, bytes, pat, pes, pmt};

/// PAT sections that pass before the first program is given up.
const PATIENCE: usize = 32;

/// The tables of a multiplex capture whose first service has no PMT in it,
/// then `rounds` of (a PAT, a picture of program 2).
fn without_first_pmt(rounds: usize, with_pmt_one_at: Option<usize>) -> Vec<u8> {
    let mut g = Gen::default();
    let mut packets = Vec::new();
    for i in 0..rounds {
        packets.extend(g.section(0, &pat(&[(1, 0x1000), (2, 0x1001)], 0)));
        packets.extend(g.section(0x1001, &pmt(2, 0, 0x200, &[(0x1B, 0x200, &[])])));
        if with_pmt_one_at == Some(i) {
            packets.extend(g.section(0x1000, &pmt(1, 0, 0x100, &[(0x1B, 0x100, &[])])));
        }
        packets.extend(g.pes(0x200, &pes(0xE0, Some(i as u64), None, &payload(i, 300), false), None, false));
    }
    bytes(&packets)
}

fn streams(events: &[E]) -> Vec<u16> {
    events.iter().filter_map(|e| if let E::Streams(i) = e { Some(i.number) } else { None }).collect()
}

#[test]
fn a_first_listed_program_without_its_pmt_is_given_up_after_a_while_and_the_next_followed() {
    let data = without_first_pmt(PATIENCE + 8, None);
    let (events, d) = run(&data);
    assert_eq!(streams(&events), [2], "{:?}", d.counters());
    assert_eq!(d.selected(), Some(2));
    // Nothing is given before the patience is spent: the PMT may be on its way.
    let (events, d) = run(&without_first_pmt(PATIENCE - 4, None));
    assert!(streams(&events).is_empty() && d.selected() == Some(1), "{:?}", streams(&events));
    // Every chunking tells the same.
    let (bytewise, _) = run_with(&data, 1, Limits::default(), None);
    assert_eq!(events_of(&data), bytewise);
}

fn events_of(data: &[u8]) -> Vec<E> {
    run(data).0
}

#[test]
fn the_first_programs_pmt_arriving_late_does_not_move_the_stream() {
    let (events, d) = run(&without_first_pmt(PATIENCE + 20, Some(PATIENCE + 10)));
    assert_eq!(streams(&events), [2], "kept once chosen");
    assert_eq!(d.selected(), Some(2));
    // Before the patience is spent it does take the first.
    let (events, d) = run(&without_first_pmt(PATIENCE + 20, Some(PATIENCE - 8)));
    assert_eq!(streams(&events), [1], "{:?}", d.counters());
}

#[test]
fn selecting_a_program_by_number_never_waits_for_the_first() {
    let data = without_first_pmt(4, None);
    let (events, _) = run_with(&data, 400, Limits::default(), Some(Selection::Number(2)));
    assert_eq!(streams(&events), [2]);
}

/// A byte lost or added anywhere in any packet never gives a PES that was
/// not written whole.
#[test]
fn a_byte_lost_or_added_at_any_offset_never_gives_a_corrupt_pes() {
    let b = built(6);
    let check = |packets: &[Vec<u8>], what: &str, k: usize, j: usize| {
        let (events, _) = run(&bytes(packets));
        let mut left = b.want.clone();
        for g in got(&events) {
            let Some(at) = left.iter().position(|w| *w == g) else {
                panic!("{what} {j} of packet {k}: a PES of {} bytes was never written", g.1.len())
            };
            left.remove(at);
        }
    };
    for k in 0..b.packets.len() {
        for j in 0..188 {
            let mut packets = b.packets.clone();
            packets[k].remove(j);
            check(&packets, "lost byte", k, j);
            let mut packets = b.packets.clone();
            packets[k].insert(j, 0x47);
            check(&packets, "added byte", k, j);
        }
    }
}
