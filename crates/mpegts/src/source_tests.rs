//! The source on streams made by hand: how pictures are put together from
//! PES whatever their cut, what is waited for after a loss, and each bound.
//! Audio is `source_audio_tests.rs`; the real FFmpeg streams are
//! `tests/source_ffmpeg.rs`.

use oxrtc_core::frame::{NalUnits, validate_avcc};
use oxrtc_core::{Codec, CodecParams};

use crate::source_fixtures::{A, Ts, V, annex_b, aud, idr, p_slice, pps, sps};
use crate::source_types::SourceEvent as E;
use crate::{SourceLimits, TsSource};

pub(super) fn run_with(data: &[u8], chunk: usize, limits: SourceLimits) -> (Vec<E>, TsSource) {
    let mut source = TsSource::with_limits(limits);
    let mut events = Vec::new();
    for c in data.chunks(chunk.max(1)) {
        source.push(c, &mut events);
    }
    source.finish(&mut events);
    (events, source)
}

pub(super) fn run(data: &[u8]) -> (Vec<E>, TsSource) {
    run_with(data, data.len(), SourceLimits::default())
}

/// (track, pts, keyframe, the NAL units) of every frame.
type Pic = (u8, i64, bool, Vec<Vec<u8>>);

pub(super) fn pictures(events: &[E]) -> Vec<Pic> {
    events
        .iter()
        .filter_map(|e| match e {
            E::Frame { track, pts, keyframe, data, .. } => {
                assert!(validate_avcc(data).is_ok(), "a frame that is not AVCC");
                Some((*track, *pts, *keyframe, NalUnits::new(data).map(<[u8]>::to_vec).collect()))
            }
            _ => None,
        })
        .collect()
}

pub(super) fn pts_of(i: u64) -> u64 {
    900_000 + i * 3600
}

/// IDR, P, P, IDR (without parameter sets): four access units, one PES each.
pub(super) fn gop() -> Vec<u8> {
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    let aus = [
        annex_b(&[&aud(), &sps(), &pps(), &idr(0, 40)]),
        annex_b(&[&aud(), &p_slice(0, 1, 20)]),
        annex_b(&[&aud(), &p_slice(0, 2, 20)]),
        annex_b(&[&aud(), &idr(0, 50)]),
    ];
    for (i, au) in aus.iter().enumerate() {
        ts.pes(V, 0xE0, Some(pts_of(i as u64)), None, au);
    }
    ts.bytes()
}

#[test]
fn pes_become_frames_with_the_parameter_sets_ahead_of_every_keyframe() {
    let (events, source) = run(&gop());
    let pics = pictures(&events);
    assert_eq!(pics.len(), 4, "{events:?}");
    assert_eq!(
        pics.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>(),
        [(0, true), (3600, false), (7200, false), (10800, true)]
    );
    // No delimiter; the keyframe that carried no parameter sets gets them.
    assert_eq!(pics[0].3, [sps(), pps(), idr(0, 40)]);
    assert_eq!(pics[1].3, [p_slice(0, 1, 20)]);
    assert_eq!(pics[3].3, [sps(), pps(), idr(0, 50)]);
    let tracks = events.iter().find_map(|e| if let E::Tracks(t) = e { Some(t) } else { None }).unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!((tracks[0].codec, tracks[0].clock_rate), (Codec::H264, 90_000));
    assert!(matches!(&tracks[0].params, CodecParams::H264 { sps: s, pps: p } if **s == sps() && **p == pps()));
    assert_eq!(source.counters().frames, 4);
    // The tracks come before the first frame, once.
    assert!(matches!(events.first(), Some(E::Tracks(_))));
    assert_eq!(events.iter().filter(|e| matches!(e, E::Tracks(_))).count(), 1);
}

#[test]
fn any_chunking_gives_the_same_events() {
    let data = gop();
    let (whole, _) = run(&data);
    for chunk in [1, 7, 187, 188, 189, 1000] {
        let (pieces, _) = run_with(&data, chunk, SourceLimits::default());
        assert_eq!(pieces, whole, "chunks of {chunk}");
    }
}

#[test]
fn several_access_units_in_one_pes_and_one_across_two_are_told_apart() {
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    ts.pes(V, 0xE0, Some(pts_of(1)), None, &annex_b(&[&p_slice(0, 1, 10)]));
    // Three access units in one PES: only the first has a time, the others
    // follow it by the step the stream has shown.
    ts.pes(V, 0xE0, Some(pts_of(2)), None, &annex_b(&[&p_slice(0, 2, 10), &p_slice(0, 3, 10), &p_slice(0, 4, 10)]));
    // One access unit cut in the middle of a NAL unit, the second PES with no time.
    let whole = annex_b(&[&p_slice(0, 5, 300)]);
    let (head, tail) = whole.split_at(100);
    ts.pes(V, 0xE0, Some(pts_of(5)), None, head);
    ts.pes(V, 0xE0, None, None, tail);
    ts.pes(V, 0xE0, Some(pts_of(6)), None, &annex_b(&[&p_slice(0, 6, 10)]));
    let (events, _) = run(&ts.bytes());
    let pics = pictures(&events);
    assert_eq!(pics.iter().map(|p| p.1).collect::<Vec<_>>(), [0, 3600, 7200, 10800, 14400, 18000, 21600]);
    assert_eq!(pics[5].3, [p_slice(0, 5, 300)], "the unit cut across two PES is whole");
    assert_eq!(pics[0].3, [sps(), pps(), idr(0, 30)]);
}

#[test]
fn slices_in_their_own_pes_make_one_picture() {
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    ts.pes(V, 0xE0, Some(pts_of(1)), None, &annex_b(&[&p_slice(0, 1, 10)]));
    // The second slice of the same picture, with a time of its own: not a new picture.
    ts.pes(V, 0xE0, Some(pts_of(1)), None, &annex_b(&[&p_slice(40, 1, 10)]));
    ts.pes(V, 0xE0, Some(pts_of(2)), None, &annex_b(&[&p_slice(0, 2, 10)]));
    let (events, _) = run(&ts.bytes());
    let pics = pictures(&events);
    assert_eq!(pics.len(), 3);
    assert_eq!(pics[1].3, [p_slice(0, 1, 10), p_slice(40, 1, 10)]);
}

#[test]
fn a_decoder_waits_for_a_keyframe_after_a_lost_packet() {
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    let before = ts.packets.len();
    ts.pes(V, 0xE0, Some(pts_of(1)), None, &annex_b(&[&p_slice(0, 1, 800)]));
    let after = ts.packets.len();
    ts.pes(V, 0xE0, Some(pts_of(2)), None, &annex_b(&[&p_slice(0, 2, 10)]));
    ts.pes(V, 0xE0, Some(pts_of(3)), None, &annex_b(&[&idr(0, 30)]));
    ts.pes(V, 0xE0, Some(pts_of(4)), None, &annex_b(&[&p_slice(0, 1, 10)]));
    // Lose a packet in the middle of the second PES.
    ts.packets.remove(before + (after - before) / 2);
    let (events, source) = run(&ts.bytes());
    assert!(events.iter().any(|e| matches!(e, E::Discontinuity { announced: false, .. })), "{events:?}");
    let pics = pictures(&events);
    // The first IDR, then nothing until the next one; the pictures between are dropped.
    assert_eq!(pics.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>(), [(0, true), (10800, true), (14400, false)]);
    assert!(source.counters().waiting_for_keyframe >= 1);
}

#[test]
fn a_new_sps_changes_the_track() {
    let mut other = sps();
    other[3] = 31; // another level
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    ts.pes(V, 0xE0, Some(pts_of(1)), None, &annex_b(&[&other, &pps(), &idr(0, 31)]));
    let (events, _) = run(&ts.bytes());
    let changed: Vec<_> = events.iter().filter(|e| matches!(e, E::TrackChanged { .. })).collect();
    assert_eq!(changed.len(), 1, "{events:?}");
    // It comes before the frame it applies to.
    let at = events.iter().position(|e| matches!(e, E::TrackChanged { .. })).unwrap();
    assert!(matches!(events.get(at + 1), Some(E::Frame { pts: 3600, .. })));
    let E::TrackChanged { info, .. } = changed[0] else { unreachable!() };
    assert!(matches!(&info.params, CodecParams::H264 { sps: s, .. } if **s == other));
}

#[test]
fn a_picture_over_the_bound_is_dropped_and_the_next_keyframe_starts_again() {
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    ts.pes(V, 0xE0, Some(pts_of(1)), None, &annex_b(&[&p_slice(0, 1, 5000)]));
    ts.pes(V, 0xE0, Some(pts_of(2)), None, &annex_b(&[&p_slice(0, 2, 10)]));
    ts.pes(V, 0xE0, Some(pts_of(3)), None, &annex_b(&[&idr(0, 30)]));
    let limits = SourceLimits { max_au_bytes: 1000, ..SourceLimits::default() };
    let (events, source) = run_with(&ts.bytes(), 1000, limits);
    let pics = pictures(&events);
    assert_eq!(pics.iter().map(|p| p.1).collect::<Vec<_>>(), [0, 10800]);
    assert_eq!(source.counters().oversize_units, 1);
}

#[test]
fn an_access_unit_of_too_many_units_is_dropped() {
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    let many: Vec<Vec<u8>> = (0..20).map(|_| vec![0x06, 0x01, 0x01]).collect();
    let refs: Vec<&[u8]> = many.iter().map(Vec::as_slice).collect();
    let mut au = annex_b(&refs);
    au.extend(annex_b(&[&p_slice(0, 1, 10)]));
    ts.pes(V, 0xE0, Some(pts_of(1)), None, &au);
    let limits = SourceLimits { max_units_per_au: 8, ..SourceLimits::default() };
    let (events, source) = run_with(&ts.bytes(), 1000, limits);
    assert_eq!(pictures(&events).len(), 1);
    assert_eq!(source.counters().oversize_units, 1);
}

#[test]
fn times_are_continuous_across_the_33_bit_wrap() {
    let top = (1u64 << 33) - 3 * 3600;
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    ts.pes(V, 0xE0, Some(top), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    for i in 1..6u64 {
        ts.pes(V, 0xE0, Some((top + i * 3600) & ((1 << 33) - 1)), None, &annex_b(&[&p_slice(0, i as u32, 10)]));
    }
    let (events, source) = run(&ts.bytes());
    let times: Vec<i64> = pictures(&events).iter().map(|p| p.1).collect();
    assert_eq!(times, [0, 3600, 7200, 10800, 14400, 18000]);
    assert_eq!(source.counters().clock_jumps, 0);
}

#[test]
fn a_clock_that_jumps_is_closed_up() {
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    ts.pes(V, 0xE0, Some(pts_of(1)), None, &annex_b(&[&p_slice(0, 1, 10)]));
    // The sender restarts its clock, near 0 (more than 10 s back).
    ts.pes(V, 0xE0, Some(1_000), None, &annex_b(&[&p_slice(0, 2, 10)]));
    ts.pes(V, 0xE0, Some(4_600), None, &annex_b(&[&p_slice(0, 3, 10)]));
    let (events, source) = run(&ts.bytes());
    let times: Vec<i64> = pictures(&events).iter().map(|p| p.1).collect();
    assert_eq!(times, [0, 3600, 6600, 10_200]);
    assert_eq!(source.counters().clock_jumps, 1);
}

#[test]
fn b_frames_keep_their_decode_times() {
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    let t = pts_of(0);
    ts.pes(V, 0xE0, Some(t + 7200), Some(t), &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    ts.pes(V, 0xE0, Some(t + 10800), Some(t + 3600), &annex_b(&[&p_slice(0, 1, 10)]));
    ts.pes(V, 0xE0, Some(t + 14400), Some(t + 7200), &annex_b(&[&p_slice(0, 2, 10)]));
    let (events, _) = run(&ts.bytes());
    let got: Vec<(i64, Option<i64>)> = events
        .iter()
        .filter_map(|e| if let E::Frame { pts, dts, .. } = e { Some((*pts, *dts)) } else { None })
        .collect();
    // The origin is the earliest time of the stream, its first decode time.
    assert_eq!(got, [(7200, Some(0)), (10800, Some(3600)), (14400, Some(7200))]);
}

#[test]
fn streams_this_version_does_not_read_are_skipped_once_and_nothing_readable_fails() {
    // MPEG-2 video with MPEG audio: nothing is read.
    let mut ts = Ts::new(&[(0x02, V, &[]), (0x03, A, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &[0, 0, 1, 0xB3]);
    let (events, _) = run(&ts.bytes());
    let skipped: Vec<u16> =
        events.iter().filter_map(|e| if let E::Skipped { pid, .. } = e { Some(*pid) } else { None }).collect();
    assert_eq!(skipped, [V, A]);
    assert!(events.contains(&E::Failed { reason: crate::NO_SUPPORTED_CODEC }));
    assert!(crate::NO_SUPPORTED_CODEC.starts_with("the stream doesn't contain any supported codec"));
    // With an H.264 stream beside them they are skipped and the rest is read.
    let mut ts = Ts::new(&[(0x1B, V, &[]), (0x03, A, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    let (events, _) = run(&ts.bytes());
    assert!(events.iter().any(|e| matches!(e, E::Skipped { index: 2, pid: A, stream_type: 3, .. })));
    assert!(!events.iter().any(|e| matches!(e, E::Failed { .. })));
    assert_eq!(pictures(&events).len(), 1);
}

#[test]
fn a_stream_that_never_shows_itself_is_waited_for_by_the_streams_time_then_left_out() {
    let mut ts = Ts::new(&[(0x1B, V, &[]), (0x0F, A, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    for i in 1..40u64 {
        ts.pes(V, 0xE0, Some(pts_of(i)), None, &annex_b(&[&p_slice(0, (i % 16) as u32, 10)]));
    }
    let (events, _) = run(&ts.bytes());
    // After 1 s of the stream (25 pictures at 3600 ticks) the video is announced alone.
    assert!(matches!(&events[0], E::Tracks(t) if t.len() == 1), "{:?}", events.first());
    assert_eq!(pictures(&events).len(), 40);
    // A stream cut short: nothing is announced until the caller gives up or the stream ends.
    let mut short = Ts::new(&[(0x1B, V, &[]), (0x0F, A, &[])]);
    short.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    for i in 1..8u64 {
        short.pes(V, 0xE0, Some(pts_of(i)), None, &annex_b(&[&p_slice(0, i as u32, 30)]));
    }
    let mut source = TsSource::new();
    let mut events = Vec::new();
    source.push(&short.bytes(), &mut events);
    assert!(events.is_empty(), "{events:?}");
    source.give_up_probing(&mut events);
    assert!(matches!(events.first(), Some(E::Tracks(t)) if t.len() == 1), "{events:?}");
    assert!(!pictures(&events).is_empty());
    source.finish(&mut events);
    assert_eq!(pictures(&events).len(), 8);
}

#[test]
fn a_stream_that_shows_itself_late_is_added_after_the_others() {
    let mut ts = Ts::new(&[(0x1B, V, &[]), (0x90, A, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    for i in 1..30u64 {
        ts.pes(V, 0xE0, Some(pts_of(i)), None, &annex_b(&[&p_slice(0, (i % 16) as u32, 10)]));
    }
    ts.pes(A, 0xC0, Some(pts_of(31)), None, &[0x55; 160]);
    ts.pes(V, 0xE0, Some(pts_of(31)), None, &annex_b(&[&p_slice(0, 1, 10)]));
    let (events, _) = run(&ts.bytes());
    let lists: Vec<usize> =
        events.iter().filter_map(|e| if let E::Tracks(t) = e { Some(t.len()) } else { None }).collect();
    assert_eq!(lists, [1, 2]);
    let audio =
        events.iter().find_map(|e| if let E::Frame { track: 1, pts, .. } = e { Some(*pts) } else { None }).unwrap();
    assert_eq!(audio, 31 * 3600 * 8000 / 90_000);
}

#[test]
fn a_changed_pmt_with_the_same_streams_says_nothing_and_a_removed_stream_says_the_tracks_again() {
    let both = [(0x1B, V, &[][..]), (0x90, A, &[][..])];
    let mut ts = Ts::new(&both);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    ts.pes(A, 0xC0, Some(pts_of(0)), None, &[0x55; 160]);
    ts.pes(V, 0xE0, Some(pts_of(1)), None, &annex_b(&[&p_slice(0, 1, 10)]));
    ts.pes(A, 0xC0, Some(pts_of(1)), None, &[0x55; 160]);
    ts.tables(1, &both);
    ts.pes(V, 0xE0, Some(pts_of(2)), None, &annex_b(&[&p_slice(0, 2, 10)]));
    ts.pes(A, 0xC0, Some(pts_of(2)), None, &[0x55; 160]);
    ts.tables(2, &both[..1]);
    ts.pes(V, 0xE0, Some(pts_of(3)), None, &annex_b(&[&p_slice(0, 3, 10)]));
    ts.pes(V, 0xE0, Some(pts_of(4)), None, &annex_b(&[&p_slice(0, 4, 10)]));
    let (events, _) = run(&ts.bytes());
    let lists: Vec<usize> =
        events.iter().filter_map(|e| if let E::Tracks(t) = e { Some(t.len()) } else { None }).collect();
    assert_eq!(lists, [2, 1], "{events:?}");
}

#[test]
fn finish_gives_the_last_picture() {
    let mut ts = Ts::new(&[(0x1B, V, &[])]);
    ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    let (events, _) = run(&ts.bytes());
    assert_eq!(pictures(&events).len(), 1);
}
