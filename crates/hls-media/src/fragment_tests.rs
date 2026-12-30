//! Fragments read: times, keyframes, every `tfhd` and `trun` shape, length
//! prefix sizes, in-band parameter sets, auxiliary boxes, the round trip
//! through oxrtc's own writer.

use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, Frame};
use oxrtc_mp4::{Options, Writer};

use crate::build::*;
use crate::build_frag::*;
use crate::{FragmentEvent, FragmentReader, Init, ReadFrame, SkipReason};

pub(crate) fn au(units: &[&[u8]], prefix: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for unit in units {
        out.extend(&u32::try_from(unit.len()).unwrap().to_be_bytes()[4 - prefix..]);
        out.extend(*unit);
    }
    out
}

pub(crate) fn idr() -> Vec<u8> {
    au(&[&H264_SPS, &H264_PPS, &[0x65, 1, 2, 3, 4, 5, 6, 7]], 4)
}

pub(crate) fn delta(fill: u8) -> Vec<u8> {
    au(&[&[0x41, fill, fill, fill, fill]], 4)
}

pub(crate) fn smp(duration: u32, cts: i32, flags: u32, data: Vec<u8>) -> Smp {
    Smp { duration, cts, flags, data }
}

pub(crate) fn av_init() -> Init {
    Init::parse(&init(&[avc_track(1), aac_track(2)], 2, &[])).unwrap()
}

pub(crate) fn frames(events: &[FragmentEvent]) -> Vec<&ReadFrame> {
    events
        .iter()
        .filter_map(|e| match e {
            FragmentEvent::Frame(f) => Some(f),
            _ => None,
        })
        .collect()
}

pub(crate) fn read(reader: &mut FragmentReader, data: Vec<u8>) -> Vec<FragmentEvent> {
    reader.read(&Bytes::from(data)).unwrap().events
}

#[test]
fn video_and_audio_frames_with_their_times_and_flags() {
    let mut reader = FragmentReader::new(&av_init());
    assert_eq!(reader.tracks().len(), 2);
    let video = Traf::new(
        1,
        Some(900_000),
        vec![smp(3000, 6000, KEY, idr()), smp(3000, 3000, DELTA, delta(1)), smp(3000, -3000, DELTA, delta(2))],
    );
    let sound = Traf::new(2, Some(480_000), vec![smp(1024, 0, KEY, vec![9; 40]), smp(1024, 0, KEY, vec![8; 41])]);
    let events = read(&mut reader, fragment(1, &[video, sound]));
    let got = frames(&events);
    assert_eq!(got.len(), 5, "{events:?}");
    // Decode order across the two tracks: audio at 10.000 s and 10.021 s
    // between pictures at 10.000, 10.033 and 10.067 s.
    let seen: Vec<(u8, i64, i64, bool, u64)> =
        got.iter().map(|f| (f.frame.track, f.frame.pts, f.dts, f.frame.keyframe, f.ticks)).collect();
    assert_eq!(
        seen,
        vec![
            (0, 906_000, 900_000, true, 900_000),
            (1, 480_000, 480_000, true, 480_000),
            (1, 481_024, 481_024, true, 481_024),
            (0, 906_000, 903_000, false, 903_000),
            (0, 903_000, 906_000, false, 906_000),
        ]
    );
    assert_eq!(got.first().map(|f| f.frame.data.to_vec()), Some(idr()));
    assert!(!events.iter().any(|e| matches!(e, FragmentEvent::Tracks(_) | FragmentEvent::Skipped { .. })));
}

#[test]
fn a_clock_that_is_not_the_timescale_is_converted_exactly() {
    // A 44.1 kHz AAC track in the core's 44.1 kHz clock is itself; a track
    // whose timescale is 1000 (some packagers) lands on 90 kHz exactly.
    let entry = visual(b"avc1", 640, 360, &avcc(4, &[&H264_SPS], &[&H264_PPS]));
    let spec = TrackSpec { id: 1, handler: b"vide", timescale: 1000, language: 0x55C4, entry, edit: None, wide: false };
    let init = Init::parse(&init(&[trak(&spec)], 1, &[])).unwrap();
    let mut reader = FragmentReader::new(&init);
    let t = Traf::new(1, Some(123_456_789_012), vec![smp(40, 80, KEY, idr()), smp(40, 0, DELTA, delta(1))]);
    let events = read(&mut reader, fragment(1, &[t]));
    let got = frames(&events);
    assert_eq!(got.first().map(|f| f.dts), Some(123_456_789_012 * 90));
    assert_eq!(got.first().map(|f| f.frame.pts), Some((123_456_789_012 + 80) * 90));
    assert_eq!(got.get(1).map(|f| f.dts), Some((123_456_789_012 + 40) * 90));
}

#[test]
fn defaults_flags_and_offsets_in_every_combination() {
    let samples = || vec![smp(3000, 0, KEY, idr()), smp(3000, 0, DELTA, delta(1)), smp(3000, 0, DELTA, delta(2))];
    let want = |events: &[FragmentEvent]| -> Vec<(i64, bool, Vec<u8>)> {
        frames(events).iter().map(|f| (f.dts, f.frame.keyframe, f.frame.data.to_vec())).collect()
    };
    let truth = vec![(0, true, idr()), (3000, false, delta(1)), (6000, false, delta(2))];
    for base in [Base::Moof, Base::Legacy, Base::Data, Base::Absolute(0)] {
        for defaults in [(None, None, None), (Some(3000), None, None), (Some(3000), Some(0), Some(DELTA))] {
            for first in [None, Some(KEY)] {
                for version in [0u8, 1] {
                    for tfdt in [None, Some((0u8, 0u64)), Some((1, 0))] {
                        let mut t = Traf::new(1, None, samples());
                        t.tfdt = tfdt;
                        t.base = base;
                        t.version = version;
                        t.first_flags = first;
                        // Whatever a default or a first-sample flag gives, the
                        // sample says it itself.
                        t.defaults = (defaults.0, None, defaults.2);
                        let mut reader = FragmentReader::new(&av_init());
                        let events = read(&mut reader, fragment(1, std::slice::from_ref(&t)));
                        assert_eq!(want(&events), truth, "{base:?} {defaults:?} {first:?} v{version} {tfdt:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_run_with_no_data_offset_starts_at_the_base() {
    let mut t = Traf::new(1, Some(0), vec![smp(3000, 0, KEY, idr()), smp(3000, 0, DELTA, delta(1))]);
    t.base = Base::Data;
    t.offset = Offset::None;
    let mut reader = FragmentReader::new(&av_init());
    assert_eq!(frames(&read(&mut reader, fragment(1, &[t]))).len(), 2);
}

#[test]
fn a_second_traf_in_the_legacy_way_starts_where_the_first_ended() {
    let mut a = Traf::new(1, Some(0), vec![smp(3000, 0, KEY, idr())]);
    a.base = Base::Legacy;
    let mut b = Traf::new(2, Some(0), vec![smp(1024, 0, KEY, vec![5; 33])]);
    b.base = Base::Legacy;
    let mut reader = FragmentReader::new(&av_init());
    let events = read(&mut reader, fragment(1, &[a, b]));
    let got = frames(&events);
    assert_eq!(got.len(), 2, "{events:?}");
    assert_eq!(got[1].frame.data.to_vec(), vec![5; 33]);
}

#[test]
fn sizes_durations_and_flags_come_from_the_defaults_when_the_run_has_none() {
    // tfhd gives the duration and the size; the run gives nothing per sample.
    let mut t = Traf::new(1, Some(1000), vec![smp(0, 0, 0, delta(1)), smp(0, 0, 0, delta(2)), smp(0, 0, 0, delta(3))]);
    t.fields = Fields { duration: false, size: false, flags: false, cts: false };
    t.defaults = (Some(3600), Some(u32::try_from(delta(1).len()).unwrap()), Some(DELTA));
    t.first_flags = Some(KEY);
    let mut reader = FragmentReader::new(&av_init());
    let events = read(&mut reader, fragment(1, &[t]));
    let got: Vec<(i64, bool)> = frames(&events).iter().map(|f| (f.dts, f.frame.keyframe)).collect();
    assert_eq!(got, vec![(1000, true), (4600, false), (8200, false)]);
}

#[test]
fn trex_defaults_and_a_missing_tfdt_continue_the_track() {
    // The init's trex says 3000 ticks, 5 bytes... not here: zeros. A track
    // without tfdt continues from the end of its last sample, across segments.
    let mut reader = FragmentReader::new(&av_init());
    let first = Traf::new(1, Some(90_000), vec![smp(3000, 0, KEY, idr()), smp(3000, 0, DELTA, delta(1))]);
    let second = Traf::new(1, None, vec![smp(3000, 0, DELTA, delta(2))]);
    let a = read(&mut reader, fragment(1, &[first]));
    let b = read(&mut reader, fragment(2, &[second]));
    assert_eq!(frames(&a).len(), 2);
    assert_eq!(frames(&b).first().map(|f| f.dts), Some(96_000));
}

#[test]
fn a_segment_of_several_parts_and_boxes_that_are_skipped() {
    let mut reader = FragmentReader::new(&av_init());
    let mut data = bx(b"styp", b"msdh\0\0\0\0msdhmsix");
    data.extend(bx(b"sidx", &[0; 40]));
    data.extend(bx(b"prft", &[0; 20]));
    data.extend(bx(b"emsg", &[0; 30]));
    data.extend(fragment(1, &[Traf::new(1, Some(0), vec![smp(3000, 0, KEY, idr())])]));
    data.extend(bx(b"free", &[0; 9]));
    data.extend(bx(b"emsg", &[0; 12]));
    data.extend(fragment(2, &[Traf::new(1, Some(3000), vec![smp(3000, 0, DELTA, delta(1))])]));
    data.extend(bx(b"zzzz", &[1, 2, 3]));
    let read = reader.read(&Bytes::from(data)).unwrap();
    assert_eq!(frames(&read.events).len(), 2);
    assert_eq!((read.stats.fragments, read.stats.emsg, read.stats.frames, read.stats.skipped), (2, 2, 2, 0));
}

#[test]
fn every_nal_length_size_is_rewritten_to_four_bytes() {
    for size in 1u8..=4 {
        let entry = visual(b"avc1", 640, 360, &avcc(size, &[&H264_SPS], &[&H264_PPS]));
        let spec =
            TrackSpec { id: 1, handler: b"vide", timescale: 90_000, language: 0x55C4, entry, edit: None, wide: false };
        let init = Init::parse(&init(&[trak(&spec)], 1, &[])).unwrap();
        let mut reader = FragmentReader::new(&init);
        let prefix = usize::from(size);
        let key = au(&[&H264_SPS, &H264_PPS, &[0x65, 9, 9, 9]], prefix);
        let other = au(&[&[0x41, 1, 2, 3]], prefix);
        let t = Traf::new(1, Some(0), vec![smp(3000, 0, KEY, key), smp(3000, 0, DELTA, other)]);
        let events = read(&mut reader, fragment(1, &[t]));
        let got = frames(&events);
        assert_eq!(got.len(), 2, "length size {size}: {events:?}");
        assert_eq!(got[0].frame.data.to_vec(), au(&[&H264_SPS, &H264_PPS, &[0x65, 9, 9, 9]], 4));
        assert_eq!(got[1].frame.data.to_vec(), au(&[&[0x41, 1, 2, 3]], 4));
        oxrtc_core::frame::validate_avcc(&got[0].frame.data).unwrap();
        assert!(events.iter().all(|e| !matches!(e, FragmentEvent::Tracks(_))));
    }
}

fn in_band_init(fourcc: &[u8; 4], hevc: bool) -> Init {
    let entry =
        if hevc { visual(fourcc, 1920, 1080, &hvcc(4, &[])) } else { visual(fourcc, 640, 360, &avcc(4, &[], &[])) };
    let spec =
        TrackSpec { id: 1, handler: b"vide", timescale: 90_000, language: 0x55C4, entry, edit: None, wide: false };
    Init::parse(&init(&[trak(&spec)], 1, &[])).unwrap()
}

#[test]
fn in_band_parameter_sets_announce_tracks_and_a_keyframe_comes_from_the_nal_types() {
    let mut reader = FragmentReader::new(&in_band_init(b"avc3", false));
    assert_eq!(reader.tracks().first().map(|t| t.params.clone()), Some(CodecParams::None));
    // No flags at all: the NAL types decide.
    let t = Traf::new(1, Some(0), vec![smp(3000, 0, 0, delta(1)), smp(3000, 0, 0, idr()), smp(3000, 0, 0, delta(2))]);
    let events = read(&mut reader, fragment(1, &[t]));
    let marks: Vec<String> = events
        .iter()
        .map(|e| match e {
            FragmentEvent::Frame(f) => format!("frame {}", f.frame.keyframe),
            FragmentEvent::Tracks(t) => format!("tracks {}", t.len()),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(marks, ["frame false", "tracks 1", "frame true", "frame false"]);
    let params = reader.tracks().first().map(|t| t.params.clone());
    assert!(matches!(params, Some(CodecParams::H264 { .. })), "{params:?}");
    // The same sets again change nothing; other sets are a new Tracks event
    // before their frame.
    let again = Traf::new(1, Some(9000), vec![smp(3000, 0, 0, idr())]);
    assert!(!read(&mut reader, fragment(2, &[again])).iter().any(|e| matches!(e, FragmentEvent::Tracks(_))));
    let mut sps = H264_SPS;
    sps[3] = 0x1f;
    let changed = Traf::new(1, Some(12_000), vec![smp(3000, 0, 0, au(&[&sps, &H264_PPS, &[0x65, 1, 1, 1]], 4))]);
    let events = read(&mut reader, fragment(3, &[changed]));
    assert!(matches!(events.first(), Some(FragmentEvent::Tracks(t)) if t.len() == 1), "{events:?}");
    assert!(matches!(events.get(1), Some(FragmentEvent::Frame(_))));
}

#[test]
fn h265_in_band_sets_and_keyframes() {
    let mut reader = FragmentReader::new(&in_band_init(b"hev1", true));
    let key = au(&[&H265_VPS, &H265_SPS, &H265_PPS, &[19 << 1, 1, 0xAA, 0xBB]], 4);
    let trail = au(&[&[1 << 1, 1, 0xCC, 0xDD]], 4);
    let t = Traf::new(1, Some(0), vec![smp(3000, 0, 0, key), smp(3000, 0, 0, trail)]);
    let events = read(&mut reader, fragment(1, &[t]));
    assert!(matches!(events.first(), Some(FragmentEvent::Tracks(_))), "{events:?}");
    let got = frames(&events);
    assert_eq!((got[0].frame.keyframe, got[1].frame.keyframe), (true, false));
    assert!(matches!(reader.tracks()[0].params, CodecParams::H265 { .. }));
    assert_eq!(reader.tracks()[0].codec, Codec::H265);
}

#[test]
fn a_track_the_init_lacks_and_one_oxrtc_does_not_carry_are_skipped_beside_the_rest() {
    let av01 = visual(b"av01", 640, 360, &bx(b"av1C", &[0x81, 0, 0, 0]));
    let spec = TrackSpec {
        id: 3,
        handler: b"vide",
        timescale: 90_000,
        language: 0x55C4,
        entry: av01,
        edit: None,
        wide: false,
    };
    let init = Init::parse(&init(&[avc_track(1), trak(&spec)], 3, &[])).unwrap();
    let mut reader = FragmentReader::new(&init);
    assert_eq!(reader.tracks().len(), 1);
    let trafs = [
        Traf::new(1, Some(0), vec![smp(3000, 0, KEY, idr())]),
        Traf::new(3, Some(0), vec![smp(3000, 0, KEY, vec![1, 2, 3])]),
        Traf::new(9, Some(0), vec![smp(3000, 0, KEY, vec![1, 2, 3])]),
    ];
    let events = read(&mut reader, fragment(1, &trafs));
    assert_eq!(frames(&events).len(), 1);
    let skipped: Vec<(u32, SkipReason)> = events
        .iter()
        .filter_map(|e| match e {
            FragmentEvent::Skipped { track_id, reason } => Some((*track_id, *reason)),
            _ => None,
        })
        .collect();
    assert_eq!(skipped, vec![(3, SkipReason::Unsupported), (9, SkipReason::UnknownTrack)]);
}

#[test]
fn a_sample_that_cannot_be_a_frame_is_skipped_and_the_next_one_is_read() {
    let mut reader = FragmentReader::new(&av_init());
    let bad_nal = vec![0, 0, 0, 40, 0x41, 1];
    let t = Traf::new(
        1,
        Some(0),
        vec![smp(3000, 0, KEY, idr()), smp(3000, 0, DELTA, bad_nal), smp(3000, 0, DELTA, delta(7))],
    );
    let events = read(&mut reader, fragment(1, &[t]));
    assert_eq!(frames(&events).len(), 2);
    assert!(events.iter().any(|e| matches!(e, FragmentEvent::Skipped { reason: SkipReason::BadSample(_), .. })));
    // Time still ran over the bad sample.
    assert_eq!(frames(&events).get(1).map(|f| f.dts), Some(6000));
}

#[test]
fn encrypted_tracks_are_handed_over_with_their_auxiliary_boxes() {
    let entry =
        visual(b"encv", 640, 360, &[avcc(4, &[&H264_SPS], &[&H264_PPS]), sinf(b"avc1", b"cenc", None, None)].concat());
    let spec =
        TrackSpec { id: 1, handler: b"vide", timescale: 90_000, language: 0x55C4, entry, edit: None, wide: false };
    let init = Init::parse(&init(&[trak(&spec)], 1, &[])).unwrap();
    let mut reader = FragmentReader::new(&init);
    let mut t = Traf::new(1, Some(0), vec![smp(3000, 0, KEY, vec![1; 30]), smp(3000, 0, DELTA, vec![2; 20])]);
    t.extra =
        vec![full(b"senc", 0, &[0, 0, 0, 0]), full(b"saiz", 0, &[0, 0, 0, 0, 8, 0, 0, 0, 2]), bx(b"saio", &[0; 8])];
    let events = read(&mut reader, fragment(1, &[t]));
    let [FragmentEvent::Encrypted(run)] = &events[..] else { panic!("{events:?}") };
    assert_eq!(run.track_id, 1);
    assert_eq!(run.samples.iter().map(|s| s.data.len()).collect::<Vec<_>>(), [30, 20]);
    assert!(run.aux.senc.is_some() && run.aux.saiz.is_some() && run.aux.saio.is_some());
}

fn round_trip(tracks: &[oxrtc_core::TrackInfo], frames_in: &[(usize, Frame)]) {
    let mut writer = Writer::new(tracks, Options::default()).unwrap();
    let mut segment = Vec::new();
    for (track, frame) in frames_in {
        if let Some(part) = writer.push(*track, frame).unwrap() {
            segment.extend(part.bytes);
        }
    }
    if let Some(part) = writer.flush().unwrap() {
        segment.extend(part.bytes);
    }
    let init = Init::parse(writer.init_segment()).unwrap();
    let mut reader = FragmentReader::new(&init);
    let events = read(&mut reader, segment);
    let got = frames(&events);
    assert_eq!(got.len(), frames_in.len(), "{events:?}");
    let mut by_track: Vec<Vec<&ReadFrame>> = vec![Vec::new(); tracks.len()];
    for f in &got {
        by_track[usize::from(f.frame.track)].push(f);
    }
    for (track, list) in by_track.iter().enumerate() {
        let sent: Vec<&Frame> = frames_in.iter().filter(|(t, _)| *t == track).map(|(_, f)| f).collect();
        assert_eq!(list.len(), sent.len());
        for (read, sent) in list.iter().zip(sent) {
            // The writer lays samples end to end: a picture lands within one
            // step (1/25 s) of its source time and the error never grows; a
            // sound, whose length the content gives, lands on it.
            let slack = if tracks[track].kind == oxrtc_core::MediaKind::Video { 3600 } else { 0 };
            assert!(
                (read.frame.pts - sent.pts).abs() <= slack,
                "track {track}: {} against {}",
                read.frame.pts,
                sent.pts
            );
            assert_eq!(read.frame.keyframe, sent.keyframe || tracks[track].kind != oxrtc_core::MediaKind::Video);
            assert_eq!(read.frame.data, sent.data);
        }
    }
}

#[test]
fn oxrtc_writers_fragments_read_back_identical() {
    use oxrtc_core::TrackInfo;
    let video = TrackInfo::video(Codec::H264)
        .with_params(CodecParams::H264 { sps: Bytes::from_static(&H264_SPS), pps: Bytes::from_static(&H264_PPS) });
    let aac = TrackInfo::audio(Codec::Aac, 48_000, 2)
        .with_params(CodecParams::Aac { config: Bytes::from_static(&ASC_LC_48K_STEREO) });
    let mut input = Vec::new();
    let mut seed = 0x2545_F491u32;
    for n in 0..120i64 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let key = n % 30 == 0;
        let data = if key { idr() } else { delta((seed >> 24) as u8) };
        input.push((0, Frame::new(0, 1_000_000 + n * 3000, key, Bytes::from(data))));
        if n % 2 == 0 {
            let len = 20 + (seed >> 28) as usize;
            input.push((1, Frame::new(1, 500_000 + n / 2 * 1024, true, Bytes::from(vec![(seed >> 16) as u8; len]))));
        }
    }
    round_trip(&[video, aac], &input);
}
