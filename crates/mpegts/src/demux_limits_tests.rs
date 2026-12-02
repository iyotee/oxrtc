//! The demuxer's bounds and refusals, on streams made by hand (`testgen`):
//! scrambled programs, the PES, the bytes held, the tables, a section, the end
//! of a stream, noise. The reads and the damage they survive are in
//! `demux_tests.rs`.

use super::tests::{Built, V, built, got, payload, per_pid, pes_of, run, run_with, tables};
use super::*;
use crate::events::DemuxEvent as E;
use crate::testgen::{self, Gen, bytes, pat, pes, pmt};

fn scrambled(b: &Built, from: usize) -> Vec<u8> {
    let mut packets = b.packets.clone();
    for p in packets.iter_mut().skip(from) {
        if (u16::from(p[1] & 0x1F) << 8 | u16::from(p[2])) == V {
            p[3] |= 0x80;
        }
    }
    bytes(&packets)
}

#[test]
fn a_scrambled_program_is_refused_once_after_a_bounded_run() {
    let b = built(40);
    let limits = Limits { max_scrambled_run: 5, ..Limits::default() };
    let (events, d) = run_with(&scrambled(&b, 0), 700, limits.clone(), None);
    let refused: Vec<_> = events.iter().filter(|e| matches!(e, E::Refused { .. })).collect();
    assert_eq!(refused, [&E::Refused { program: 1, reason: Refusal::Scrambled }]);
    assert_eq!(Refusal::Scrambled.to_string(), "scrambled");
    assert!(per_pid(&got(&events), V).is_empty());
    assert!(d.counters().scrambled_packets >= 5 && d.counters().refused_packets > 0);
    let at = events.iter().position(|e| matches!(e, E::Refused { .. })).unwrap();
    assert!(
        events[at..].iter().all(|e| !matches!(e, E::Pes(_))),
        "a refused program gives nothing more, its sound too"
    );
    // A few scrambled packets are lost packets, not a refusal.
    let mut packets = b.packets.clone();
    for p in packets.iter_mut().skip(b.starts[10] + 1).take(2) {
        p[3] |= 0x80;
    }
    let (events, d) = run_with(&bytes(&packets), 700, limits, None);
    assert!(events.iter().all(|e| !matches!(e, E::Refused { .. })));
    assert_eq!(d.counters().scrambled_packets, 2);
}

#[test]
fn selecting_again_clears_a_refusal() {
    let b = built(30);
    let data = scrambled(&b, 0);
    let limits = Limits { max_scrambled_run: 4, ..Limits::default() };
    let mut d = Demuxer::with_limits(limits);
    let mut events = Vec::new();
    let (a, rest) = data.split_at(188 * 60);
    d.push(a, &mut events);
    assert!(events.iter().any(|e| matches!(e, E::Refused { .. })));
    events.clear();
    d.select(Selection::First);
    d.push(rest, &mut events);
    assert!(events.iter().any(|e| matches!(e, E::Refused { .. })), "refused again, as it is still scrambled");
}

#[test]
fn the_pes_is_bounded() {
    let mut g = Gen::default();
    let mut packets = tables(&mut g, 0);
    packets.extend(g.pes(V, &pes(0xE0, Some(1), None, &payload(1, 5000), false), None, false));
    packets.extend(g.pes(V, &pes(0xE0, Some(2), None, &payload(2, 500), false), None, false));
    let limits = Limits { max_pes_bytes: 1000, ..Limits::default() };
    let (events, d) = run_with(&bytes(&packets), 188, limits, None);
    assert_eq!(per_pid(&got(&events), V), [payload(2, 500)]);
    assert_eq!(d.counters().oversize_pes, 1);
}

#[test]
fn the_bytes_held_are_bounded() {
    let mut g = Gen::default();
    let mut packets = tables(&mut g, 0);
    packets.extend(g.pes(V, &pes(0xE0, Some(1), None, &payload(1, 100_000), false), None, false));
    packets.extend(g.pes(V, &pes(0xE0, Some(2), None, &payload(2, 500), false), None, false));
    let limits = Limits { max_held_bytes: 300_000, ..Limits::default() };
    let (events, d) = run_with(&bytes(&packets), 188, limits, None);
    assert_eq!(d.counters().held_drops, 1);
    assert_eq!(per_pid(&got(&events), V), [payload(2, 500)]);
    // Without the bound the same stream is read whole.
    let (events, d) = run(&bytes(&packets));
    assert_eq!(per_pid(&got(&events), V).len(), 2);
    assert_eq!(d.counters().held_drops, 0);
}

#[test]
fn a_pmt_lists_at_most_32_streams_and_a_pat_64_programs() {
    let mut g = Gen::default();
    let streams: Vec<testgen::Entry<'_>> = (0..40u16).map(|i| (0x1B, 0x100 + i, &[][..])).collect();
    let mut packets = g.section(0, &pat(&[(1, 0x1000)], 0));
    packets.extend(g.section(0x1000, &pmt(1, 0, 0x100, &streams)));
    let (events, d) = run(&bytes(&packets));
    let Some(E::Streams(info)) = events.first() else { panic!() };
    assert_eq!(info.streams.len(), 32);
    assert_eq!(d.counters().streams_dropped, 8);
    let entries: Vec<(u16, u16)> = (1..=70u16).map(|n| (n, 0x1000 + n)).collect();
    let mut g = Gen::default();
    let packets = g.section(0, &pat(&entries, 0));
    let (_, d) = run(&bytes(&packets));
    assert_eq!(d.programs().len(), 64);
    assert_eq!(d.counters().programs_dropped, 6);
    // And what is lowered is held to.
    let limits = Limits { max_pids: 4, max_programs: 3, ..Limits::default() };
    let (_, d) = run_with(&bytes(&packets), 188, limits, None);
    assert_eq!(d.programs().len(), 3);
}

#[test]
fn a_section_is_bounded() {
    let mut g = Gen::default();
    let streams: Vec<testgen::Entry<'_>> = (0..20u16).map(|i| (0x1B, 0x100 + i, &[][..])).collect();
    let mut packets = g.section(0, &pat(&[(1, 0x1000)], 0));
    packets.extend(g.section(0x1000, &pmt(1, 0, 0x100, &streams)));
    let limits = Limits { max_section_bytes: 100, ..Limits::default() };
    let (events, d) = run_with(&bytes(&packets), 188, limits, None);
    assert!(events.is_empty());
    assert_eq!(d.counters().oversize_sections, 1);
    // A section that claims 4095 bytes and never ends holds no more than that.
    let mut hostile = vec![0x47, 0x50, 0x00, 0x10, 0, 2, 0xBF, 0xFF, 0, 0, 0, 0];
    hostile.resize(188, 7);
    let mut packets = Vec::new();
    for i in 0..30u8 {
        let mut p = hostile.clone();
        p[3] = 0x10 | (i & 0x0F);
        if i > 0 {
            p[1] = 0x10;
        }
        packets.push(p);
    }
    let mut g = Gen::default();
    let mut all = g.section(0, &pat(&[(1, 0x1000), (2, 0x1000)], 0));
    all.extend(packets.into_iter().map(|mut p| {
        p[1] = (p[1] & 0xE0) | 0x10;
        p[2] = 0x00;
        p
    }));
    let (_, d) = run_with(&bytes(&all), 188, Limits::default(), None);
    assert!(d.held_bytes() <= d.limits().max_held_bytes);
}

#[test]
fn finish_closes_what_is_open_and_the_next_stream_is_read_again() {
    let b = built(6);
    let mut d = Demuxer::new();
    let mut events = Vec::new();
    d.push(&bytes(&b.packets), &mut events);
    let before = pes_of(&events).len();
    d.finish(&mut events);
    assert_eq!(pes_of(&events).len(), 12);
    assert!(before < 12);
    assert_eq!(d.held_bytes(), 0);
    let streams = events.iter().filter(|e| matches!(e, E::Streams(_))).count();
    d.push(&bytes(&b.packets), &mut events);
    d.finish(&mut events);
    assert_eq!(pes_of(&events).len(), 24);
    assert_eq!(events.iter().filter(|e| matches!(e, E::Streams(_))).count(), streams, "the tables are kept");
}

#[test]
fn nothing_but_noise_gives_nothing_and_holds_little() {
    let mut noise: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    noise.extend_from_slice(&[0x47; 3000]);
    let (events, d) = run_with(&noise, 777, Limits::default(), None);
    assert!(pes_of(&events).is_empty());
    assert!(d.counters().skipped_bytes > 100_000);
}
