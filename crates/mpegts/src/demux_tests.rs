//! The demuxer on streams made by hand (`testgen`): what it reads, how it
//! carries on past damage, and each bound it holds. The real FFmpeg streams
//! are `tests/demux_ffmpeg.rs`.

use super::*;
use crate::events::{DemuxEvent as E, PesPacket};
use crate::program::StreamKind;
use crate::testgen::{self, Gen, bytes, null_packet, pat, pes, pmt, strided};

const V: u16 = 0x100;
const A: u16 = 0x101;

fn payload(i: usize, len: usize) -> Vec<u8> {
    (0..len).map(|k| (k * 7 + i * 13) as u8).collect()
}

fn tables(g: &mut Gen, version: u8) -> Vec<Vec<u8>> {
    let mut out = g.section(0, &pat(&[(1, 0x1000)], 0));
    out.extend(g.section(0x1000, &pmt(1, version, V, &[(0x1B, V, &[]), (0x0F, A, &[])])));
    out
}

struct Built {
    packets: Vec<Vec<u8>>,
    /// (PID, elementary stream bytes) of every PES, in the order written.
    want: Vec<(u16, Vec<u8>)>,
    /// The index in `packets` of each PES's first packet.
    starts: Vec<usize>,
}

fn built(frames: usize) -> Built {
    let mut g = Gen::default();
    let mut packets = tables(&mut g, 0);
    let (mut want, mut starts) = (Vec::new(), Vec::new());
    for i in 0..frames {
        if i % 4 == 3 {
            packets.extend(tables(&mut g, 0));
        }
        let t = 90_000 + i as u64 * 3600;
        let v = payload(i, 100 + i * 173 % 2500);
        starts.push(packets.len());
        packets.extend(g.pes(V, &pes(0xE0, Some(t), Some(t - 3600), &v, false), Some(i as u64 * 300 * 3600), i % 3 == 0));
        want.push((V, v));
        let a = payload(i + 50, 40 + i * 29 % 300);
        starts.push(packets.len());
        packets.extend(g.pes(A, &pes(0xC0, Some(t), None, &a, true), None, false));
        want.push((A, a));
    }
    Built { packets, want, starts }
}

fn run_with(data: &[u8], chunk: usize, limits: Limits, select: Option<Selection>) -> (Vec<E>, Demuxer) {
    let mut d = Demuxer::with_limits(limits);
    if let Some(s) = select {
        d.select(s);
    }
    let mut events = Vec::new();
    for c in data.chunks(chunk.max(1)) {
        d.push(c, &mut events);
        assert!(d.held_bytes() <= d.limits().max_held_bytes, "held {} bytes", d.held_bytes());
    }
    d.finish(&mut events);
    (events, d)
}

fn run(data: &[u8]) -> (Vec<E>, Demuxer) {
    run_with(data, data.len(), Limits::default(), None)
}

fn pes_of(events: &[E]) -> Vec<&PesPacket> {
    events.iter().filter_map(|e| if let E::Pes(p) = e { Some(p) } else { None }).collect()
}

fn got(events: &[E]) -> Vec<(u16, Vec<u8>)> {
    pes_of(events).iter().map(|p| (p.pid, p.data.to_vec())).collect()
}

fn per_pid(list: &[(u16, Vec<u8>)], pid: u16) -> Vec<Vec<u8>> {
    list.iter().filter(|(p, _)| *p == pid).map(|(_, d)| d.clone()).collect()
}

/// Every PES given is a whole one that was written, and none twice.
fn assert_only_whole(events: &[E], want: &[(u16, Vec<u8>)]) {
    let mut left = want.to_vec();
    for g in got(events) {
        let at = left.iter().position(|w| *w == g).unwrap_or_else(|| panic!("a PES of {} bytes was never written", g.1.len()));
        left.remove(at);
    }
}

#[test]
fn a_program_and_its_pes_are_read() {
    let b = built(10);
    let (events, d) = run(&bytes(&b.packets));
    let Some(E::Streams(info)) = events.first() else { panic!("{:?}", events.first()) };
    assert_eq!((info.number, info.version, info.pcr_pid), (1, Some(0), Some(V)));
    let kinds: Vec<_> = info.streams.iter().map(|s| (s.pid, s.kind)).collect();
    assert_eq!(kinds, [(V, StreamKind::H264), (A, StreamKind::AacAdts)]);
    let g = got(&events);
    assert_eq!(per_pid(&g, V), per_pid(&b.want, V));
    assert_eq!(per_pid(&g, A), per_pid(&b.want, A));
    assert_eq!(events.iter().filter(|e| matches!(e, E::Streams(_))).count(), 1, "repeated tables say nothing");
    assert_eq!(d.counters().pes, 20);
    assert_eq!((d.counters().packets, d.selected()), (b.packets.len() as u64, Some(1)));
    let mut d = Demuxer::new();
    let mut events = Vec::new();
    d.push(&bytes(&b.packets), &mut events);
    assert_eq!(d.stride(), Some(188));
    assert!(d.held_bytes() > 0, "the last PES, of no declared length, is still open");
    d.finish(&mut events);
    assert_eq!(d.held_bytes(), 0);
}

#[test]
fn times_pcr_and_random_access_are_given() {
    let b = built(6);
    let (events, _) = run(&bytes(&b.packets));
    let video: Vec<_> = pes_of(&events).into_iter().filter(|p| p.pid == V).collect();
    for (i, p) in video.iter().enumerate() {
        let t = 90_000 + i as u64 * 3600;
        assert_eq!((p.pts, p.dts, p.stream_id), (Some(t), Some(t - 3600), 0xE0));
        assert_eq!(p.pcr, Some(i as u64 * 300 * 3600));
        assert_eq!(p.random_access, i % 3 == 0);
    }
    let pcrs: Vec<u64> = events.iter().filter_map(|e| if let E::Pcr { value, .. } = e { Some(*value) } else { None }).collect();
    assert_eq!(pcrs.len(), 6);
    assert_eq!(pcrs.get(5), Some(&(5 * 300 * 3600)));
}

#[test]
fn a_pcr_only_pid_gives_pcr_events() {
    let mut g = Gen::default();
    let mut packets = g.section(0, &pat(&[(1, 0x1000)], 0));
    packets.extend(g.section(0x1000, &pmt(1, 0, 0x1FF, &[(0x1B, V, &[])])));
    for i in 0..3u64 {
        let base = 1000 + i * 3600;
        let mut p = vec![0x47, 0x01, 0xFF, 0x20 | 0, 183, 0x10];
        p.extend_from_slice(&[(base >> 25) as u8, (base >> 17) as u8, (base >> 9) as u8, (base >> 1) as u8, ((base & 1) as u8) << 7 | 0x7E, 0]);
        p.resize(188, 0xFF);
        packets.push(p);
    }
    let (events, d) = run(&bytes(&packets));
    let pcrs: Vec<_> = events.iter().filter_map(|e| if let E::Pcr { pid, value } = e { Some((*pid, *value)) } else { None }).collect();
    assert_eq!(pcrs, [(0x1FF, 300_000), (0x1FF, 300 * 4600), (0x1FF, 300 * 8200)]);
    assert_eq!(d.counters().ignored_packets, 0);
}

fn damaged() -> Vec<u8> {
    let b = built(14);
    let mut packets = b.packets.clone();
    packets.insert(30, null_packet());
    let dup = packets[41].clone();
    packets.insert(42, dup);
    packets.remove(55);
    let mut bytes = bytes(&packets);
    bytes.splice(900..900, [1, 2, 3, 4, 5]);
    bytes
}

#[test]
fn any_chunking_gives_the_same_events() {
    let data = damaged();
    let (whole, d) = run(&data);
    assert!(pes_of(&whole).len() > 10 && d.counters().duplicates == 1 && d.counters().sync_losses >= 1);
    for chunk in [1, 2, 3, 5, 7, 100, 187, 188, 189, 191, 192, 204, 205, 376, 1000, 4096, 65_535, 65_536, 70_000] {
        let (events, c) = run_with(&data, chunk, Limits::default(), None);
        assert_eq!(events, whole, "chunks of {chunk}");
        assert_eq!(c.counters(), d.counters(), "chunks of {chunk}");
    }
}

#[test]
fn m2ts_and_reed_solomon_strides_read_the_same() {
    let b = built(8);
    let (plain, _) = run(&bytes(&b.packets));
    for stride in [192, 204] {
        let data = strided(&b.packets, stride);
        let (events, d) = run(&data);
        assert_eq!(events, plain, "stride {stride}");
        assert_eq!(d.stride(), None, "finish forgets the alignment");
        let mut d = Demuxer::new();
        d.push(&data, &mut Vec::new());
        assert_eq!(d.stride(), Some(stride));
        let (events, _) = run_with(&data, 1, Limits::default(), None);
        assert_eq!(events, plain, "stride {stride} in single bytes");
    }
    let mut mid = bytes(&b.packets[..40]);
    mid.extend(strided(&b.packets[40..], 192));
    let (events, _) = run(&mid);
    assert_only_whole(&events, &b.want);
}

#[test]
fn bytes_before_the_first_packet_are_skipped_and_counted() {
    let b = built(8);
    let (clean, _) = run(&bytes(&b.packets));
    let mut data = vec![0x47, 0x00, 0x47, 0x47, 0x12];
    data.extend_from_slice(&[0x47; 20]);
    data.extend(bytes(&b.packets));
    let (events, d) = run_with(&data, 100, Limits::default(), None);
    assert_eq!(events, clean);
    assert_eq!(d.counters().skipped_bytes, 25);
    assert_eq!(d.counters().sync_losses, 0);
}

#[test]
fn a_stream_of_fewer_than_five_packets_is_read_when_it_ends() {
    let mut g = Gen::default();
    let mut packets = g.section(0, &pat(&[(1, 0x1000)], 0));
    packets.extend(g.section(0x1000, &pmt(1, 0, V, &[(0x1B, V, &[])])));
    packets.extend(g.pes(V, &pes(0xE0, Some(1), None, &[1, 2, 3], false), None, false));
    let data = bytes(&packets);
    let mut d = Demuxer::new();
    let mut events = Vec::new();
    d.push(&data, &mut events);
    assert!(events.is_empty(), "not believed before five sync bytes");
    d.finish(&mut events);
    assert!(matches!(events.first(), Some(E::Streams(_))));
    assert_eq!(got(&events), [(V, vec![1, 2, 3])]);
}

#[test]
fn lost_alignment_drops_what_was_in_progress_and_comes_back() {
    let b = built(10);
    let mut packets = b.packets.clone();
    let at = b.starts[8] + 1; // inside the video PES of frame 4
    let tail = bytes(&packets.split_off(at));
    let mut data = bytes(&packets);
    data.extend_from_slice(&[9, 9, 9, 9, 9, 9, 9]);
    data.extend(tail);
    let (events, d) = run(&data);
    assert_eq!(d.counters().sync_losses, 1);
    assert!(events.contains(&E::Discontinuity { pid: V, announced: false }));
    assert!(events.contains(&E::Discontinuity { pid: A, announced: false }));
    assert_only_whole(&events, &b.want);
    let g = got(&events);
    assert!(per_pid(&g, V).len() >= 8 && per_pid(&g, A).len() >= 9, "recovered: {} video, {} sound", per_pid(&g, V).len(), per_pid(&g, A).len());
    assert!(d.counters().lost_pes >= 1);
}

#[test]
fn a_byte_lost_anywhere_never_gives_a_corrupt_pes() {
    let b = built(12);
    for k in 5..b.packets.len() - 6 {
        let mut packets = b.packets.clone();
        packets[k].remove(100);
        let (events, _) = run(&bytes(&packets));
        assert_only_whole(&events, &b.want);
    }
}

#[test]
fn a_transport_error_packet_is_dropped_and_its_pes_with_it() {
    let b = built(8);
    let mut packets = b.packets.clone();
    let k = b.starts[4] + 1;
    packets[k][1] |= 0x80;
    let (events, d) = run(&bytes(&packets));
    assert_eq!(d.counters().tei_packets, 1);
    assert_only_whole(&events, &b.want);
    assert_eq!(per_pid(&got(&events), V).len(), 7);
    assert!(events.iter().any(|e| matches!(e, E::Discontinuity { pid: V, announced: false })));
}

#[test]
fn null_packets_are_skipped() {
    let b = built(8);
    let (clean, _) = run(&bytes(&b.packets));
    let mut packets = Vec::new();
    for p in &b.packets {
        packets.push(p.clone());
        packets.push(null_packet());
    }
    let (events, d) = run(&bytes(&packets));
    assert_eq!(events, clean);
    assert_eq!(d.counters().null_packets, b.packets.len() as u64);
}

#[test]
fn a_bad_crc_loses_the_table() {
    let b = built(6);
    let mut packets = b.packets.clone();
    packets[1][12] ^= 0xFF; // the PMT
    let (events, d) = run(&bytes(&packets));
    assert!(d.counters().crc_errors >= 1);
    assert!(events.iter().all(|e| !matches!(e, E::Streams(_) | E::Pes(_))) || d.counters().sections > 0);
    // The PMT repeats every fourth frame: the stream is read from there on.
    assert!(matches!(events.iter().find(|e| matches!(e, E::Streams(_))), Some(E::Streams(_))));
    assert_only_whole(&events, &b.want);
}

fn two_programs(g: &mut Gen) -> Vec<Vec<u8>> {
    let mut out = g.section(0, &pat(&[(0, 0x10), (1, 0x1000), (2, 0x1001)], 0));
    out.extend(g.section(0x1000, &pmt(1, 0, V, &[(0x1B, V, &[]), (0x0F, A, &[])])));
    out.extend(g.section(0x1001, &pmt(2, 3, 0x200, &[(0x24, 0x200, &[]), (0x06, 0x201, &[0x05, 4, b'O', b'p', b'u', b's'])])));
    out
}

#[test]
fn several_programs_are_listed_and_one_is_followed() {
    let mut g = Gen::default();
    let mut packets = two_programs(&mut g);
    for i in 0..5usize {
        packets.extend(g.pes(V, &pes(0xE0, Some(i as u64), None, &payload(i, 300), false), None, false));
        packets.extend(g.pes(0x200, &pes(0xE0, Some(i as u64), None, &payload(i, 500), false), None, false));
        packets.extend(g.pes(0x201, &pes(0xBD, Some(i as u64), None, &payload(i, 50), true), None, false));
    }
    let data = bytes(&packets);
    let (events, d) = run(&data);
    assert_eq!(d.programs().len(), 2);
    assert_eq!(d.programs()[1].streams[1].kind, StreamKind::Opus);
    assert_eq!(d.programs()[1].version, Some(3));
    assert!(pes_of(&events).iter().all(|p| p.pid == V), "the first program is followed");
    let (events, d) = run_with(&data, 500, Limits::default(), Some(Selection::Number(2)));
    assert_eq!(d.selected(), Some(2));
    let Some(E::Streams(info)) = events.first() else { panic!() };
    assert_eq!((info.number, info.pcr_pid, info.version), (2, Some(0x200), Some(3)));
    assert!(pes_of(&events).iter().all(|p| p.pid != V));
    assert_eq!(pes_of(&events).iter().filter(|p| p.pid == 0x201).count(), 5);
    let (events, _) = run_with(&data, 500, Limits::default(), Some(Selection::Number(9)));
    assert!(events.is_empty(), "a program that is not there gives nothing: {events:?}");
}

#[test]
fn another_program_can_be_selected_while_reading() {
    let mut g = Gen::default();
    let mut packets = two_programs(&mut g);
    for i in 0..6usize {
        packets.extend(g.pes(V, &pes(0xE0, Some(i as u64), None, &payload(i, 300), false), None, false));
        packets.extend(g.pes(0x200, &pes(0xE0, Some(i as u64), None, &payload(i, 500), false), None, false));
    }
    let mut d = Demuxer::new();
    let mut events = Vec::new();
    let (a, b) = packets.split_at(12);
    d.push(&bytes(a), &mut events);
    events.clear();
    d.select(Selection::Number(2));
    d.push(&bytes(b), &mut events);
    assert!(matches!(events.first(), Some(E::Streams(i)) if i.number == 2));
    d.finish(&mut events);
    assert!(pes_of(&events).iter().any(|p| p.pid == 0x200));
}

#[test]
fn a_new_pmt_version_or_new_contents_say_the_streams_again() {
    let mut g = Gen::default();
    let mut packets = g.section(0, &pat(&[(1, 0x1000)], 0));
    packets.extend(g.section(0x1000, &pmt(1, 0, V, &[(0x1B, V, &[])])));
    for i in 0..3usize {
        packets.extend(g.pes(V, &pes(0xE0, Some(i as u64), None, &payload(i, 200), false), None, false));
    }
    packets.extend(g.section(0x1000, &pmt(1, 1, 0x102, &[(0x24, 0x102, &[]), (0x06, 0x103, &[0x05, 4, b'O', b'p', b'u', b's'])])));
    for i in 0..3usize {
        packets.extend(g.pes(0x102, &pes(0xE0, Some(i as u64), None, &payload(i, 200), false), None, false));
        packets.extend(g.pes(V, &pes(0xE0, Some(i as u64), None, &payload(i, 200), false), None, false));
    }
    // The same version, other contents: a concatenation of two encodes.
    packets.extend(g.section(0x1000, &pmt(1, 1, V, &[(0x1B, V, &[])])));
    // A table that is not current changes nothing.
    packets.extend(g.section(0x1000, &testgen::long_section(2, 1, 9, false, &testgen::pmt_body(0x300, &[(0x1B, 0x300, &[])]))));
    packets.extend(g.pes(V, &pes(0xE0, Some(9), None, &payload(9, 200), false), None, false));
    let (events, d) = run(&bytes(&packets));
    let streams: Vec<_> = events.iter().filter_map(|e| if let E::Streams(i) = e { Some(i) } else { None }).collect();
    assert_eq!(streams.len(), 3);
    assert_eq!((streams[1].version, streams[1].streams.len(), streams[1].streams[1].kind), (Some(1), 2, StreamKind::Opus));
    assert_eq!((streams[2].version, streams[2].pcr_pid), (Some(1), Some(V)));
    // A stream no longer listed gives up the PES it had open, and one listed again starts afresh.
    let g = got(&events);
    assert_eq!((per_pid(&g, V).len(), per_pid(&g, 0x102).len()), (2 + 1, 2));
    assert!(d.counters().ignored_sections >= 1);
}

#[test]
fn a_pmt_over_several_packets_is_read() {
    let mut g = Gen::default();
    let desc: Vec<u8> = [&[0x0A, 4][..], b"eng\x00", &[0x52, 1, 7], &[0x05, 4]].concat();
    let desc = [desc, b"HEVC".to_vec()].concat();
    let streams: Vec<testgen::Entry<'_>> = (0..24u16).map(|i| (0x1B, 0x100 + i, &desc[..])).collect();
    let section = pmt(1, 0, 0x100, &streams);
    assert!(section.len() > 400, "{}", section.len());
    let mut packets = g.section(0, &pat(&[(1, 0x1000)], 0));
    packets.extend(g.section(0x1000, &section));
    assert!(packets.len() > 3);
    let (events, _) = run(&bytes(&packets));
    let Some(E::Streams(info)) = events.first() else { panic!("{events:?}") };
    assert_eq!(info.streams.len(), 24);
    assert_eq!(info.streams[3].language, Some(*b"eng"));
    assert_eq!(info.streams[3].component_tag, Some(7));
    assert_eq!(info.streams[3].registration, Some(*b"HEVC"));
}

#[test]
fn a_pes_before_the_first_start_is_dropped_and_a_length_zero_one_closes_at_the_next_start() {
    let b = built(6);
    // Neither of the first two video PES is there to start with, the second's later packets are.
    let mut packets = b.packets.clone();
    packets.remove(b.starts[2]);
    packets.remove(b.starts[0]);
    let (events, d) = run(&bytes(&packets));
    assert_eq!((d.counters().orphan_packets, d.counters().discontinuities), (1, 0));
    assert_only_whole(&events, &b.want);
    assert_eq!(per_pid(&got(&events), V).len(), 4);
    // The first packet of a PES lost in the middle of a stream is a lost packet, and what follows of it is dropped.
    let mut packets = b.packets.clone();
    packets.remove(b.starts[4]);
    let (events, d) = run(&bytes(&packets));
    assert_eq!((d.counters().orphan_packets, d.counters().discontinuities), (2, 1), "the two packets that follow the lost one");
    assert_only_whole(&events, &b.want);
    // The PES before it, of no declared length, was open when the packet went: not known to be whole, so dropped too.
    assert_eq!(per_pid(&got(&events), V).len(), 4);
    assert_eq!(d.counters().lost_pes, 1);
}

#[test]
fn a_declared_length_closes_the_pes_and_a_short_one_is_dropped() {
    let mut g = Gen::default();
    let mut packets = tables(&mut g, 0);
    let whole = pes(0xC0, Some(5), None, &payload(1, 400), true);
    packets.extend(g.pes(A, &whole, None, false));
    let mut short = pes(0xC0, Some(6), None, &payload(2, 400), true);
    short[4] = short[4].wrapping_add(1); // declares 256 bytes more than it carries
    packets.extend(g.pes(A, &short, None, false));
    packets.extend(g.pes(A, &pes(0xC0, Some(7), None, &payload(3, 400), true), None, false));
    let (events, d) = run(&bytes(&packets));
    let g = got(&events);
    assert_eq!(per_pid(&g, A), [payload(1, 400), payload(3, 400)]);
    assert_eq!(d.counters().truncated_pes, 1);
}

#[test]
fn a_start_code_that_is_not_one_is_a_bad_pes() {
    let mut g = Gen::default();
    let mut packets = tables(&mut g, 0);
    let mut bad = pes(0xE0, Some(5), None, &payload(1, 300), false);
    bad[2] = 2;
    packets.extend(g.pes(V, &bad, None, false));
    packets.extend(g.pes(V, &pes(0xE0, Some(6), None, &payload(2, 300), false), None, false));
    let (events, d) = run(&bytes(&packets));
    assert_eq!(d.counters().bad_pes, 1);
    assert_eq!(per_pid(&got(&events), V), [payload(2, 300)]);
}

#[test]
fn a_repeated_packet_is_dropped_and_a_missing_one_is_a_discontinuity() {
    let b = built(8);
    let mut packets = b.packets.clone();
    let k = b.starts[4] + 1;
    let copy = packets[k].clone();
    packets.insert(k + 1, copy);
    let (events, d) = run(&bytes(&packets));
    assert_eq!(d.counters().duplicates, 1);
    assert_eq!(got(&events), got(&run(&bytes(&b.packets)).0));
    let mut packets = b.packets.clone();
    packets.remove(k);
    let (events, d) = run(&bytes(&packets));
    assert_eq!(d.counters().discontinuities, 1);
    assert!(events.contains(&E::Discontinuity { pid: V, announced: false }));
    assert_only_whole(&events, &b.want);
    assert_eq!(per_pid(&got(&events), V).len(), 7);
    // Three alike in a row is not a repeat.
    let mut packets = b.packets.clone();
    let copy = packets[k].clone();
    packets.insert(k + 1, copy.clone());
    packets.insert(k + 1, copy);
    let (events, d) = run(&bytes(&packets));
    assert_eq!((d.counters().duplicates, d.counters().discontinuities), (1, 1));
    assert_only_whole(&events, &b.want);
}

#[test]
fn the_senders_discontinuity_indicator_is_told_as_announced() {
    let b = built(8);
    let mut packets = b.packets.clone();
    let k = b.starts[6]; // frame 3's video: its first packet has an adaptation field
    packets[k][5] |= 0x80;
    let (events, d) = run(&bytes(&packets));
    assert!(events.contains(&E::Discontinuity { pid: V, announced: true }));
    assert_eq!(d.counters().discontinuities, 0);
    assert_eq!(per_pid(&got(&events), V).len(), 8, "nothing was lost");
}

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
    assert!(events[at..].iter().all(|e| !matches!(e, E::Pes(_))), "a refused program gives nothing more, its sound too");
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
