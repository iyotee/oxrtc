use std::time::{Duration, SystemTime};

use bytes::Bytes;
use oxrtc_core::Codec;
use oxrtc_hls_playlist::KeyMethod;

use super::*;
use crate::build::*;
use crate::build_frag::*;
use crate::fragment_tests::{delta, idr, smp};

/// AAC with this edit list.
fn sound_track(edit: Option<(u32, i32)>) -> Vec<u8> {
    let entry = audio(b"mp4a", 2, 48_000, &esds(0x40, &ASC_LC_48K_STEREO));
    trak(&TrackSpec { id: 2, handler: b"soun", timescale: 48_000, language: 0x55C4, entry, edit, wide: false })
}

fn av_map() -> Bytes {
    Bytes::from(init(&[avc_track(1), sound_track(None)], 2, &[]))
}

/// A segment with a picture and a sound at these times, in milliseconds.
fn segment(video_ms: u64, audio_ms: u64) -> Bytes {
    let video = Traf::new(1, Some(video_ms * 90), vec![smp(3600, 0, KEY, idr()), smp(3600, 0, DELTA, delta(1))]);
    let sound = Traf::new(2, Some(audio_ms * 48), vec![smp(1024, 0, KEY, vec![9; 40])]);
    Bytes::from(fragment(1, &[video, sound]))
}

fn ctx(msn: u64) -> SegmentCtx {
    SegmentCtx { msn, map: Some(av_map()), ..SegmentCtx::default() }
}

fn frames(events: &[Event]) -> Vec<(u8, u128)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Frame(f) => Some((f.track, f.media_time.as_millis())),
            _ => None,
        })
        .collect()
}

fn count(events: &[Event], wanted: &Event) -> usize {
    events.iter().filter(|e| *e == wanted).count()
}

#[test]
fn the_tracks_are_said_once_and_the_frames_follow_on_one_clock() {
    let mut reader = SegmentReader::new();
    let events = reader.push(&segment(90_000, 90_300), &ctx(0)).unwrap();
    let Some(Event::Tracks(tracks)) = events.first() else { panic!("{events:?}") };
    assert_eq!(tracks.iter().map(|t| t.codec).collect::<Vec<_>>(), [Codec::H264, Codec::Aac]);
    assert_eq!(reader.tracks().len(), 2);
    assert_eq!(frames(&events), [(0, 0), (0, 40), (1, 300)]);
    let events = reader.push(&segment(90_080, 90_321), &ctx(1)).unwrap();
    assert!(!events.iter().any(|e| matches!(e, Event::Tracks(_) | Event::Discontinuity)));
    assert_eq!(frames(&events), [(0, 80), (0, 120), (1, 321)]);
}

#[test]
fn a_discontinuity_and_a_restarted_origin_are_told_and_time_goes_on() {
    let mut reader = SegmentReader::new();
    reader.push(&segment(90_000, 90_000), &ctx(0)).unwrap();
    let announced = SegmentCtx { discontinuity: true, ..ctx(1) };
    let events = reader.push(&segment(0, 300), &announced).unwrap();
    assert_eq!(count(&events, &Event::Discontinuity), 1);
    assert_eq!(frames(&events), [(0, 80), (0, 120), (1, 380)]);
    // The origin starts again at media sequence 0 with nothing said.
    reader.push(&segment(80, 380), &ctx(2)).unwrap();
    let events = reader.push(&segment(0, 0), &ctx(3)).unwrap();
    assert_eq!(count(&events, &Event::Discontinuity), 0, "within a second: held, not a break");
    reader.push(&segment(60_000, 60_000), &ctx(4)).unwrap();
    let events = reader.push(&segment(0, 0), &ctx(0)).unwrap();
    assert_eq!(count(&events, &Event::Discontinuity), 1, "{events:?}");
}

#[test]
fn a_new_map_with_other_tracks_is_a_new_track_list_and_the_same_tracks_are_not() {
    let mut reader = SegmentReader::new();
    reader.push(&segment(0, 0), &ctx(0)).unwrap();
    // The same tracks in another init (one more box): nothing to say.
    let same = Bytes::from([av_map().to_vec(), bx(b"free", &[0; 4])].concat());
    let events = reader.push(&segment(80, 80), &SegmentCtx { map: Some(same), ..ctx(1) }).unwrap();
    assert!(!events.iter().any(|e| matches!(e, Event::Tracks(_))), "{events:?}");
    // An ad with no sound.
    let ad = Bytes::from(init(&[avc_track(1)], 1, &[]));
    let video = Traf::new(1, Some(0), vec![smp(3600, 0, KEY, idr())]);
    let data = Bytes::from(fragment(1, &[video]));
    let events = reader.push(&data, &SegmentCtx { map: Some(ad), discontinuity: true, ..ctx(2) }).unwrap();
    let Some(Event::Tracks(tracks)) = events.first() else { panic!("{events:?}") };
    assert_eq!(tracks.len(), 1);
    assert_eq!(count(&events, &Event::Discontinuity), 1);
    // And back.
    let events = reader.push(&segment(160, 160), &SegmentCtx { discontinuity: true, ..ctx(3) }).unwrap();
    assert!(matches!(events.first(), Some(Event::Tracks(t)) if t.len() == 2), "{events:?}");
}

#[test]
fn parts_and_a_self_contained_segment_read_the_same() {
    let mut reader = SegmentReader::new();
    let whole = Bytes::from([av_map().to_vec(), segment(1_000, 1_000).to_vec()].concat());
    let events = reader.push(&whole, &SegmentCtx::default()).unwrap();
    assert!(matches!(events.first(), Some(Event::Tracks(_))));
    assert_eq!(frames(&events), [(0, 0), (1, 0), (0, 40)]);
    let date = SystemTime::UNIX_EPOCH + Duration::from_secs(5);
    let part = |p| SegmentCtx { msn: 1, part: Some(p), program_date_time: Some(date), ..SegmentCtx::default() };
    let first = reader.push(&segment(1_080, 1_080), &part(0)).unwrap();
    let second = reader.push(&segment(1_160, 1_160), &part(1)).unwrap();
    let walls: Vec<Duration> = [first, second]
        .concat()
        .iter()
        .filter_map(|e| match e {
            Event::Frame(f) => f.wall.and_then(|w| w.duration_since(date).ok()),
            _ => None,
        })
        .collect();
    assert_eq!(walls, [0, 0, 40, 80, 80, 120].map(Duration::from_millis));
}

#[test]
fn the_edit_list_dates_a_late_track_as_ffmpeg_does() {
    // The sound starts 300 ms late (movie timescale 1000) after 1024 priming samples.
    let map = Bytes::from(init(&[avc_track(1), sound_track(Some((300, 1024)))], 2, &[]));
    let mut reader = SegmentReader::new();
    let events = reader.push(&segment(0, 0), &SegmentCtx { map: Some(map), ..SegmentCtx::default() }).unwrap();
    // 300 ms - 21.3 ms.
    assert_eq!(frames(&events), [(0, 0), (0, 40), (1, 278)]);
}

#[test]
fn what_is_not_read_is_said_and_nothing_of_it_is_echoed() {
    let mut reader = SegmentReader::new();
    let none = SegmentCtx::default();
    let skipped = |reason| vec![Event::Skipped { reason }];
    let push =
        |reader: &mut SegmentReader, data: &'static [u8], ctx: &SegmentCtx| reader.push(&Bytes::from_static(data), ctx);
    assert_eq!(push(&mut reader, b"WEBVTT\n\n", &none), Ok(skipped(Skip::Subtitles)));
    assert_eq!(push(&mut reader, b"ID3\x04\0\0\0\0\0\0", &none), Ok(skipped(Skip::Container(Format::Packed))));
    assert_eq!(push(&mut reader, b"", &none), Ok(vec![Event::Truncated]));
    let error = push(&mut reader, b"<html>token=secret</html>", &none).unwrap_err();
    assert_eq!(error, ReadError::UnknownFormat);
    assert!(!error.to_string().contains("secret"));
    // A short transport part is what the segments before it were.
    let short = SegmentCtx { hint: Some(Format::Ts), ..SegmentCtx::default() };
    assert_eq!(push(&mut reader, &[0x47, 0x40, 0x11], &short), Ok(skipped(Skip::Container(Format::Ts))));
    assert_eq!(push(&mut reader, &[0x47, 0x40, 0x11], &none), Err(ReadError::UnknownFormat));
    // Fragments before any init.
    let events = reader.push(&segment(0, 0), &none).unwrap();
    assert_eq!(events, skipped(Skip::NoInit));
    // A key: the bytes are ciphertext. NONE is no key.
    let key = |method| ResolvedKey { method, key: [7; 16], iv: [0; 16] };
    let sealed = SegmentCtx { key: Some(key(KeyMethod::Aes128)), ..ctx(0) };
    assert_eq!(push(&mut reader, b"\x8f\x01\x02", &sealed), Ok(skipped(Skip::Encrypted)));
    let clear = SegmentCtx { key: Some(key(KeyMethod::None)), ..ctx(0) };
    assert_eq!(frames(&reader.push(&segment(0, 0), &clear).unwrap()).len(), 3);
    assert!(!format!("{:?}", key(KeyMethod::Aes128)).contains('7'), "the key is not written out");
    // A broken map is an error each time it is given.
    let broken = SegmentCtx { map: Some(Bytes::from_static(b"\0\0\0\x08ftyp")), ..ctx(1) };
    for _ in 0..2 {
        assert!(matches!(reader.push(&segment(80, 80), &broken), Err(ReadError::Init(_))));
    }
}

#[test]
fn a_cut_segment_keeps_its_whole_frames() {
    let mut reader = SegmentReader::new();
    let data = segment(0, 0);
    let events = reader.push(&data.slice(..data.len() - 10), &ctx(0)).unwrap();
    assert_eq!(events.last(), Some(&Event::Truncated));
    assert_eq!(frames(&events).len(), 2);
}

#[test]
fn a_self_contained_segment_that_is_not_one_is_not_looped_over() {
    for data in [&b"\0\0\0\0ftyp"[..], b"\0\0\0\x07ftypxx", b"\xff\xff\xff\xffftyp", b"\0\0\0\x08moof\0\0\0\x08moov"] {
        assert_eq!(moov_end(data), None, "{data:?}");
    }
    assert_eq!(moov_end(b"\0\0\0\x08ftyp\0\0\0\x08moov"), Some(16));
}
