use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, Frame, TrackInfo};

use super::*;
use crate::mux_types::{DATAGRAM, chunks};
use crate::reader::{Read, read};
use crate::{FIRST_PID, TIME_OFFSET};

const STEP: i64 = 3600;

fn h264() -> TrackInfo {
    TrackInfo::video(Codec::H264)
        .with_params(CodecParams::H264 { sps: Bytes::from_static(&[0x67, 1]), pps: Bytes::from_static(&[0x68, 2]) })
}

fn aac() -> TrackInfo {
    TrackInfo::audio(Codec::Aac, 48_000, 2).with_params(CodecParams::Aac { config: Bytes::from_static(&[0x11, 0x90]) })
}

fn picture(key: bool, fill: u8, len: usize) -> Bytes {
    let nal = [if key { 0x65 } else { 0x41 }, fill];
    let body = vec![fill; len];
    Bytes::from([&((nal.len() + len) as u32).to_be_bytes()[..], &nal, &body].concat())
}

fn video(mux: &mut StreamMux, i: i64, key: bool) -> Bytes {
    mux.push(0, &Frame::new(0, i * STEP, key, picture(key, i as u8, 300))).unwrap()
}

fn sound(mux: &mut StreamMux, track: usize, i: i64) -> Bytes {
    mux.push(track, &Frame::new(track as u8, i * 1024, true, Bytes::from_static(&[0x21; 200]))).unwrap()
}

/// `seconds` of 25 pictures a second with a keyframe each second, and the
/// sound of the second track when there is one, in the order of their times.
fn run(mux: &mut StreamMux, seconds: i64, with_sound: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut next_sound = 0;
    for i in 0..seconds * 25 {
        out.extend_from_slice(&video(mux, i, i % 25 == 0));
        while with_sound && next_sound * 1024 * 90_000 / 48_000 <= (i + 1) * STEP {
            out.extend_from_slice(&sound(mux, 1, next_sound));
            next_sound += 1;
        }
    }
    out
}

fn clock_gaps(r: &Read, pid: u16) -> Vec<u64> {
    let marks: Vec<u64> = r.pcrs.iter().filter(|m| m.pid == pid).map(|m| m.pcr).collect();
    marks.windows(2).map(|w| w[1].wrapping_sub(w[0])).collect()
}

#[test]
fn the_first_call_is_the_tables_then_the_frame() {
    let mut mux = StreamMux::new(&[h264(), aac()], MuxOptions::default()).unwrap();
    let out = sound(&mut mux, 1, 0);
    let r = read(&out).unwrap();
    assert_eq!((r.tables, r.pes.len()), (2, 1));
    // The sound is not the clock's track: a packet that carries the clock alone comes first.
    assert_eq!((r.pcrs[0].pid, r.pcrs[0].payload, r.pcrs[0].pcr), (FIRST_PID, false, 0));
    assert_eq!(r.pes[0].pts, Some(TIME_OFFSET));
    let out = video(&mut mux, 0, true);
    let r = read(&out).unwrap();
    assert_eq!(r.tables, 2, "a keyframe: the tables before it");
    assert_eq!(r.table_marks[0].packet, 0);
}

#[test]
fn the_clock_never_goes_more_than_40_ms_between_two_references_nor_back() {
    for with_sound in [false, true] {
        let mut mux = StreamMux::new(&[h264(), aac()], MuxOptions::default()).unwrap();
        let r = read(&run(&mut mux, 3, with_sound)).unwrap();
        let gaps = clock_gaps(&r, FIRST_PID);
        assert!(!gaps.is_empty());
        assert!(gaps.iter().all(|g| *g <= 3600), "{with_sound}: {:?}", gaps.iter().max());
        assert!(r.pcrs.iter().all(|m| m.pid == FIRST_PID && !m.discontinuity));
    }
}

#[test]
fn a_keyframe_has_the_tables_in_front_of_it_and_they_repeat_every_100_ms() {
    let mut mux = StreamMux::new(&[h264(), aac()], MuxOptions::default()).unwrap();
    let r = read(&run(&mut mux, 3, true)).unwrap();
    let key_starts: Vec<_> =
        (0..r.pes.len()).filter(|i| r.pes[*i].pid == FIRST_PID && r.pes[*i].random_access).collect();
    assert_eq!(key_starts.len(), 3);
    let pats: Vec<usize> = r.table_marks.iter().filter(|t| t.pid == 0).map(|t| t.packet).collect();
    // 3 s of pictures: a pair every 100 ms and one before each keyframe (the first is the start's).
    assert!((29..=33).contains(&pats.len()), "{}", pats.len());
    assert_eq!(mux.counters().tables as usize, pats.len());
    // The PAT right before the PMT, one packet each.
    for t in &r.table_marks {
        assert_eq!(t.version, 0);
    }
    assert_eq!(r.table_marks.len(), 2 * pats.len());
}

#[test]
fn sparse_pictures_get_the_clock_and_the_tables_in_between() {
    let mut mux = StreamMux::new(&[h264()], MuxOptions::default()).unwrap();
    let mut out = mux.push(0, &Frame::new(0, 0, true, picture(true, 1, 100))).unwrap().to_vec();
    out.extend_from_slice(&mux.push(0, &Frame::new(0, 2 * 90_000, true, picture(true, 2, 100))).unwrap());
    let r = read(&out).unwrap();
    let alone = r.pcrs.iter().filter(|m| !m.payload).count();
    assert_eq!(alone, 49, "a reference every 40 ms of the 2 s");
    assert_eq!(mux.counters().clock_only, 49);
    // 19 periodic pairs, one before the second keyframe, one at the start.
    assert_eq!(mux.counters().tables, 21);
    assert!(clock_gaps(&r, FIRST_PID).iter().all(|g| *g == 3600), "{:?}", clock_gaps(&r, FIRST_PID));
}

#[test]
fn sound_alone_gets_the_clock_between_its_long_frames() {
    // 64 ms frames (1024 samples at 16 kHz): a reference every 40 ms needs more than the frames carry.
    let track = TrackInfo::audio(Codec::Aac, 16_000, 1)
        .with_params(CodecParams::Aac { config: Bytes::from_static(&[0x14, 0x08]) });
    let mut mux = StreamMux::new(&[track], MuxOptions::default()).unwrap();
    let mut out = Vec::new();
    for i in 0..20 {
        out.extend_from_slice(&mux.push(0, &Frame::new(0, i * 1024, true, Bytes::from_static(&[1; 50]))).unwrap());
    }
    let r = read(&out).unwrap();
    assert!(clock_gaps(&r, FIRST_PID).iter().all(|g| *g <= 3600));
    assert!(mux.counters().clock_only > 0);
    assert!(r.pes.iter().all(|p| p.random_access && p.pcr.is_some()));
}

#[test]
fn a_restart_moves_the_pmt_version_and_marks_the_clock() {
    let mut mux = StreamMux::new(&[h264(), aac()], MuxOptions::default()).unwrap();
    let mut out = run(&mut mux, 1, true);
    mux.mark_discontinuity();
    // The source starts again from 0 (its frames carry times of their own).
    for i in 0..10 {
        out.extend_from_slice(&video(&mut mux, i, i == 0));
    }
    let r = read(&out).unwrap();
    let marked: Vec<_> = r.pcrs.iter().filter(|m| m.discontinuity).collect();
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].pid, FIRST_PID);
    let versions: Vec<u8> = r.table_marks.iter().filter(|t| t.pid != 0).map(|t| t.version).collect();
    assert_eq!((versions.first(), versions.last()), (Some(&0), Some(&1)));
    assert!(versions.windows(2).all(|w| w[0] <= w[1]), "the version moves once");
    // The tables come right before the marked reference.
    let pos = marked[0].packet;
    assert!(r.table_marks.iter().any(|t| t.pid != 0 && t.version == 1 && t.packet < pos && pos - t.packet <= 3));
    assert_eq!(mux.counters().discontinuities, 1);
    // PCR values start again.
    assert!(r.pcrs.iter().filter(|m| m.packet > pos).all(|m| m.pcr < 90_000));
}

#[test]
fn a_time_that_jumps_is_one_discontinuity_and_not_thousands_of_packets() {
    let mut mux = StreamMux::new(&[h264()], MuxOptions::default()).unwrap();
    video(&mut mux, 0, true);
    let out = mux.push(0, &Frame::new(0, 10_000 * 90_000, true, picture(true, 3, 100))).unwrap();
    assert!(out.len() < 20 * PACKET_SIZE, "{}", out.len());
    let r = read(&out).unwrap();
    assert!(r.pcrs.iter().any(|m| m.discontinuity));
    assert_eq!(mux.counters().discontinuities, 1);
    // The PMT keeps its version: nothing was asked for.
    assert!(r.table_marks.iter().all(|t| t.version == 0));
    // And back again.
    let out = video(&mut mux, 1, true);
    assert!(read(&out).unwrap().pcrs.iter().any(|m| m.discontinuity));
}

#[test]
fn a_refused_frame_writes_and_changes_nothing() {
    let mut a = StreamMux::new(&[h264(), aac()], MuxOptions::default()).unwrap();
    let mut b = a.clone();
    video(&mut a, 0, true);
    video(&mut b, 0, true);
    assert_eq!(
        a.push(1, &Frame::new(1, 5, true, Bytes::new())).unwrap_err(),
        TsError::BadFrame("an empty AAC access unit")
    );
    assert!(a.push(0, &Frame::new(0, -1, true, picture(true, 1, 4))).is_err());
    assert!(a.push_decoded(0, &Frame::new(0, 100, false, picture(false, 1, 4)), 200).is_err());
    assert!(a.push(7, &Frame::new(7, 0, true, Bytes::new())).is_err());
    assert_eq!(a.counters().refused, 4);
    for i in 1..60 {
        assert_eq!(video(&mut a, i, i % 25 == 0), video(&mut b, i, i % 25 == 0), "{i}");
    }
}

#[test]
fn b_frames_and_the_delay_are_written_as_asked() {
    let options = MuxOptions { muxdelay_ms: 200, ..MuxOptions::default() };
    let mut mux = StreamMux::new(&[h264()], options).unwrap();
    let mut out = video(&mut mux, 0, true).to_vec();
    out.extend_from_slice(
        &mux.push_decoded(0, &Frame::new(0, 4 * STEP, false, picture(false, 2, 20)), 2 * STEP).unwrap(),
    );
    let r = read(&out).unwrap();
    assert_eq!((r.pes[0].pts, r.pes[0].dts), (Some(18_000), None));
    assert_eq!((r.pes[1].pts, r.pes[1].dts), (Some(4 * 3600 + 18_000), Some(2 * 3600 + 18_000)));
    assert_eq!(r.pes[1].pcr, Some(2 * 3600), "the clock is the decode time without the delay");
    assert_eq!(mux.options().muxdelay_ms, 200);
}

#[test]
fn a_constant_rate_is_filled_with_null_packets() {
    let rate = 2_000_000;
    let options = MuxOptions { muxrate: Some(rate), ..MuxOptions::default() };
    let mut mux = StreamMux::new(&[h264(), aac()], options).unwrap();
    let out = run(&mut mux, 4, true);
    let r = read(&out).unwrap();
    assert_eq!(r.nulls as u64, mux.counters().nulls);
    assert!(r.nulls > 0);
    // 4 s at 2 Mbit/s, the last frame at 3.96 s: within 1 %.
    let want = 3.96 * f64::from(rate) / 8.0;
    let got = out.len() as f64;
    assert!((got - want).abs() / want < 0.01, "{got} against {want}");
    assert_eq!(out.len() / PACKET_SIZE, mux.counters().packets as usize);
    // No rate asked: no padding.
    let mut free = StreamMux::new(&[h264(), aac()], MuxOptions::default()).unwrap();
    assert_eq!(read(&run(&mut free, 1, true)).unwrap().nulls, 0);
}

#[test]
fn a_rate_that_cannot_hold_forgives_instead_of_padding_forever() {
    let options = MuxOptions { muxrate: Some(1_000_000_000), ..MuxOptions::default() };
    let mut mux = StreamMux::new(&[h264()], options).unwrap();
    video(&mut mux, 0, true);
    let out = mux.push(0, &Frame::new(0, 20 * 90_000, true, picture(true, 1, 10))).unwrap();
    assert!(out.len() < 5_000_000, "{}", out.len());
    assert!(mux.counters().nulls <= 20_000 * 2);
}

#[test]
fn datagrams_are_whole_packets_sharing_the_bytes() {
    let mut mux = StreamMux::new(&[h264()], MuxOptions::default()).unwrap();
    let out = video(&mut mux, 0, true);
    let pieces: Vec<Bytes> = chunks(&out, DATAGRAM).collect();
    assert_eq!(DATAGRAM, 1316);
    assert!(pieces.iter().all(|p| p.len() <= 1316 && p.len() % PACKET_SIZE == 0 && p.first() == Some(&0x47)));
    assert_eq!(pieces.iter().map(Bytes::len).sum::<usize>(), out.len());
    assert_eq!(pieces.concat(), out.to_vec());
    assert_eq!(chunks(&out, 1).next().map(|p| p.len()), Some(PACKET_SIZE), "at least one packet");
    assert_eq!(chunks(&Bytes::new(), 1316).count(), 0);
}

#[test]
fn options_out_of_their_range_are_refused() {
    let bad = [
        MuxOptions { pat_period_ms: 5, ..MuxOptions::default() },
        MuxOptions { pat_period_ms: 2000, ..MuxOptions::default() },
        MuxOptions { pcr_period_ms: 0, ..MuxOptions::default() },
        MuxOptions { pcr_period_ms: 101, ..MuxOptions::default() },
        MuxOptions { muxdelay_ms: 10_001, ..MuxOptions::default() },
        MuxOptions { muxrate: Some(10), ..MuxOptions::default() },
    ];
    for options in bad {
        assert!(matches!(StreamMux::new(&[h264()], options), Err(TsError::Options(_))), "{options:?}");
    }
    let never = MuxOptions { pat_period_ms: 0, tables_at_keyframes: false, ..MuxOptions::default() };
    let mut mux = StreamMux::new(&[h264()], never).unwrap();
    let r = read(&run(&mut mux, 2, false)).unwrap();
    assert_eq!(r.tables, 2, "only the start's");
}

#[test]
fn g711_is_carried_when_asked_and_by_the_stream_writer_only() {
    let alaw = TrackInfo::audio(Codec::Pcma, 8000, 1);
    let ulaw = TrackInfo::audio(Codec::Pcmu, 8000, 1);
    let asked = MuxOptions { g711: true, ..MuxOptions::default() };
    assert!(crate::Writer::new(std::slice::from_ref(&alaw)).is_err());
    // Not by default, and the refusal says what was measured.
    let refused = StreamMux::new(std::slice::from_ref(&alaw), MuxOptions::default()).unwrap_err();
    assert!(refused.to_string().contains("FFmpeg 8.0.1 reads"), "{refused}");
    assert!(!StreamMux::supports(&alaw, &MuxOptions::default()));
    assert!(StreamMux::supports(&alaw, &asked) && StreamMux::supports(&ulaw, &asked));
    assert!(!StreamMux::supports(&TrackInfo::audio(Codec::Pcma, 16_000, 1), &asked));
    assert!(!StreamMux::supports(&TrackInfo::audio(Codec::L16, 8000, 1), &asked));
    let mut mux = StreamMux::new(&[h264(), alaw, ulaw], asked).unwrap();
    let mut out = video(&mut mux, 0, true).to_vec();
    out.extend_from_slice(&mux.push(1, &Frame::new(1, 0, true, Bytes::from_static(&[0xD5; 160]))).unwrap());
    out.extend_from_slice(&mux.push(2, &Frame::new(2, 160, true, Bytes::from_static(&[0xFF; 160]))).unwrap());
    let r = read(&out).unwrap();
    let types: Vec<u8> = r.streams.iter().map(|s| s.stream_type).collect();
    assert_eq!(types, [0x1B, 0x90, 0x91]);
    assert_eq!(&r.pes.iter().find(|p| p.pid == FIRST_PID + 1).unwrap().data, &[0xD5; 160]);
    assert!(StreamMux::new(&[TrackInfo::video(Codec::Jpeg)], MuxOptions::default()).is_err());
    assert!(StreamMux::new(&[], MuxOptions::default()).is_err());
}

#[test]
fn the_tables_on_demand_leave_the_cadence_as_it_was() {
    let mut mux = StreamMux::new(&[h264()], MuxOptions::default()).unwrap();
    video(&mut mux, 0, true);
    let tables = mux.tables();
    assert_eq!(read(&tables).unwrap().tables, 2);
    assert_eq!(mux.counters().tables, 2);
    assert_eq!(mux.pids(), [FIRST_PID]);
}

#[test]
fn a_reader_that_joins_at_any_packet_has_the_tables_within_100_ms_and_a_keyframe_after() {
    let mut mux = StreamMux::new(&[h264(), aac()], MuxOptions::default()).unwrap();
    let out = run(&mut mux, 4, true);
    let r = read(&out).unwrap();
    let packets = out.len() / PACKET_SIZE;
    // The stream's time at packet `p`: the clock reference of the packet at or before it (the
    // first one for the packets ahead of it), so a bound that is 40 ms too wide at worst.
    let at = |p: usize| {
        let mark = r.pcrs.iter().rev().find(|m| m.packet <= p).or(r.pcrs.first());
        mark.map_or(0, |m| m.pcr)
    };
    let tables: Vec<usize> = r.table_marks.iter().filter(|t| t.pid == 0).map(|t| t.packet).collect();
    let keys: Vec<usize> = {
        // The packet each keyframe's PES starts at: the packet after its tables' two.
        let first_of = |pid: u16| r.pcrs.iter().filter(move |m| m.pid == pid && m.payload).map(|m| m.packet);
        first_of(FIRST_PID).filter(|p| out[p * PACKET_SIZE + 5] & 0x40 != 0).collect()
    };
    assert_eq!(keys.len(), 4);
    let mut worst = 0;
    for p in 0..packets - 150 {
        let next = tables.iter().find(|t| **t >= p).expect("tables after every packet but the last 150");
        worst = worst.max(at(*next) - at(p));
        assert!(keys.iter().any(|k| *k >= p) || p > keys[3], "a keyframe ahead of {p}");
    }
    assert!(worst <= 9000 + 3600, "{worst} ticks until the tables");
}
