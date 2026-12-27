//! The source's audio: ADTS and LATM AAC, Opus and G.711, on streams made by
//! hand. What FFmpeg writes is `tests/source_ffmpeg.rs`.

use oxrtc_core::aac::{Adts, AudioConfig};
use oxrtc_core::{Codec, CodecParams, MediaKind};

use crate::SourceLimits;
use crate::source_fixtures::{A, Ts, V, annex_b, idr, pps, sps};
use crate::source_tests::{pts_of, run, run_with};
use crate::source_types::SourceEvent as E;

fn adts_frame(config: &[u8], len: usize, seed: u8) -> Vec<u8> {
    let header = Adts::of(&AudioConfig::parse(config).unwrap()).unwrap().header(len).unwrap();
    let mut frame = header.to_vec();
    frame.extend((0..len).map(|i| seed.wrapping_add(i as u8)));
    frame
}

/// (track, pts, data) of every frame of `track`.
fn frames(events: &[E], track: u8) -> Vec<(i64, Vec<u8>)> {
    events
        .iter()
        .filter_map(|e| match e {
            E::Frame { track: t, pts, data, keyframe, .. } if *t == track => {
                assert!(*keyframe, "an audio frame is a point to start at");
                Some((*pts, data.to_vec()))
            }
            _ => None,
        })
        .collect()
}

fn tracks(events: &[E]) -> Vec<oxrtc_core::TrackInfo> {
    events.iter().find_map(|e| if let E::Tracks(t) = e { Some(t.clone()) } else { None }).unwrap_or_default()
}

const LC_48K_STEREO: [u8; 2] = [0x11, 0x90];

#[test]
fn adts_frames_are_split_and_dated_one_after_the_other_in_the_sample_clock() {
    let mut ts = Ts::new(&[(0x0F, A, &[])]);
    let f: Vec<Vec<u8>> = (0..7).map(|i| adts_frame(&LC_48K_STEREO, 100 + i * 7, i as u8)).collect();
    ts.pes(A, 0xC0, Some(pts_of(0)), None, &f[..3].concat());
    // The fourth frame is cut across two PES; the second PES has a time of its own.
    let (head, tail) = f[3].split_at(40);
    let mut second = head.to_vec();
    second.extend_from_slice(&[]);
    ts.pes(A, 0xC0, Some(pts_of(0) + 3 * 1920), None, &second);
    let mut third = tail.to_vec();
    third.extend_from_slice(&f[4]);
    ts.pes(A, 0xC0, Some(pts_of(0) + 4 * 1920), None, &third);
    ts.pes(A, 0xC0, Some(pts_of(0) + 5 * 1920), None, &f[5..].concat());
    let (events, source) = run(&ts.bytes());
    let t = tracks(&events);
    assert_eq!(t.len(), 1);
    assert_eq!((t[0].kind, t[0].codec, t[0].clock_rate, t[0].channels), (MediaKind::Audio, Codec::Aac, 48_000, 2));
    assert!(matches!(&t[0].params, CodecParams::Aac { config } if config[..] == LC_48K_STEREO));
    let got = frames(&events, 0);
    // The time of a frame is the sample count: 1024 a frame, and a PES's own time restarts the count.
    assert_eq!(got.iter().map(|g| g.0).collect::<Vec<_>>(), [0, 1024, 2048, 3072, 4096, 5120, 6144]);
    for (i, (_, data)) in got.iter().enumerate() {
        assert_eq!(data[..], f[i][7..], "frame {i}");
    }
    assert_eq!(source.counters().audio_garbage_bytes, 0);
}

#[test]
fn adts_garbage_between_frames_is_skipped_and_counted() {
    let mut ts = Ts::new(&[(0x0F, A, &[])]);
    let f: Vec<Vec<u8>> = (0..4).map(|i| adts_frame(&LC_48K_STEREO, 60, i as u8)).collect();
    let mut payload = f[0].clone();
    payload.extend_from_slice(&[1, 2, 3]);
    payload.extend_from_slice(&f[1]);
    payload.extend_from_slice(&f[2]);
    ts.pes(A, 0xC0, Some(pts_of(0)), None, &payload);
    let (events, source) = run(&ts.bytes());
    assert_eq!(frames(&events, 0).len(), 3);
    assert_eq!(source.counters().audio_garbage_bytes, 3);
}

#[test]
fn adts_with_a_channel_layout_it_cannot_name_is_refused_with_the_reason() {
    let mut ts = Ts::new(&[(0x0F, A, &[])]);
    // AAC-LC at 48 kHz with channel configuration 0 (a program config element).
    let mut frame = vec![0xFF, 0xF1, 0x4C, 0x00, 0x01, 0x1F, 0xFC];
    frame.push(0xAA);
    frame.extend_from_slice(&[0xFF, 0xF1, 0x4C, 0x00, 0x01, 0x1F, 0xFC, 0xBB]);
    ts.pes(A, 0xC0, Some(pts_of(0)), None, &frame);
    let (events, _) = run(&ts.bytes());
    assert!(
        events.iter().any(|e| matches!(e, E::Unreadable { pid: A, reason } if reason.contains("channel layout"))),
        "{events:?}"
    );
    assert!(events.contains(&E::Failed { reason: crate::NO_SUPPORTED_CODEC }) || tracks(&events).is_empty());
}

#[test]
fn opus_packets_come_out_of_their_control_headers_dated_by_their_duration() {
    let desc = [0x05, 4, b'O', b'p', b'u', b's', 0x7F, 2, 0x80, 2];
    let mut ts = Ts::new(&[(0x06, A, &desc)]);
    let packet = |toc: u8, n: usize| -> Vec<u8> { std::iter::once(toc).chain((0..n).map(|i| i as u8)).collect() };
    let wrap = |p: &[u8]| -> Vec<u8> {
        let mut out = vec![0x7F, 0xE0];
        out.resize(2 + p.len() / 255, 0xFF);
        out.push((p.len() % 255) as u8);
        out.extend_from_slice(p);
        out
    };
    // Two 20 ms packets and one 10 ms, then a PES a second later.
    let (p0, p1, p2) = (packet(0xF8, 90), packet(0xF8, 300), packet(0xE8, 40));
    ts.pes(A, 0xBD, Some(pts_of(0)), None, &[wrap(&p0), wrap(&p1), wrap(&p2)].concat());
    ts.pes(A, 0xBD, Some(pts_of(0) + 90_000), None, &wrap(&p0));
    let (events, _) = run(&ts.bytes());
    let t = tracks(&events);
    assert_eq!((t[0].codec, t[0].clock_rate, t[0].channels), (Codec::Opus, 48_000, 2));
    let got = frames(&events, 0);
    assert_eq!(got.iter().map(|g| g.0).collect::<Vec<_>>(), [0, 960, 1920, 48_000]);
    assert_eq!(got[1].1, p1);
}

#[test]
fn opus_beyond_two_channels_is_unreadable() {
    let desc = [0x05, 4, b'O', b'p', b'u', b's', 0x7F, 2, 0x80, 6];
    let mut ts = Ts::new(&[(0x06, A, &desc)]);
    ts.pes(A, 0xBD, Some(pts_of(0)), None, &[0x7F, 0xE0, 2, 0xF8, 1]);
    let (events, _) = run(&ts.bytes());
    assert!(events.iter().any(|e| matches!(e, E::Unreadable { pid: A, reason } if reason.contains("two channels"))));
}

#[test]
fn g711_on_0x90_and_0x91_is_dated_by_sample_count() {
    for (stream_type, codec) in [(0x90u8, Codec::Pcma), (0x91, Codec::Pcmu)] {
        let mut ts = Ts::new(&[(0x1B, V, &[]), (stream_type, A, &[])]);
        ts.pes(V, 0xE0, Some(pts_of(0)), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
        ts.pes(A, 0xC0, Some(pts_of(0)), None, &[0x55; 160]);
        // No time on the second: it follows the first by its 160 samples (20 ms).
        ts.pes(A, 0xC0, None, None, &[0x56; 160]);
        // A PES past the bound is cut: 8000 samples are two frames of 4000 at 8 kHz.
        ts.pes(A, 0xC0, Some(pts_of(0) + 90_000), None, &vec![0x57; 8000]);
        let (events, _) = run(&ts.bytes());
        let t = tracks(&events);
        assert_eq!((t[1].codec, t[1].clock_rate, t[1].channels), (codec, 8000, 1));
        let got = frames(&events, 1);
        assert_eq!(got.iter().map(|g| g.0).collect::<Vec<_>>(), [0, 160, 8000, 12_000]);
        assert_eq!(got[2].1.len(), 4000);
    }
}

#[test]
fn audio_and_video_share_one_origin() {
    let mut ts = Ts::new(&[(0x1B, V, &[]), (0x90, A, &[])]);
    // The audio starts 40 ms before the first picture's decode time.
    ts.pes(A, 0xC0, Some(pts_of(0)), None, &[0x55; 160]);
    ts.pes(V, 0xE0, Some(pts_of(0) + 3600), None, &annex_b(&[&sps(), &pps(), &idr(0, 30)]));
    let (events, _) = run_with(&ts.bytes(), 4096, SourceLimits::default());
    assert_eq!(frames(&events, 1).first().map(|f| f.0), Some(0));
    let video = events.iter().find_map(|e| if let E::Frame { track: 0, pts, .. } = e { Some(*pts) } else { None });
    assert_eq!(video, Some(3600));
}
