//! What the reader does with the streams real cameras send: a header that says
//! nothing, metadata missing or partial, a track that starts late, a clock
//! that restarts, and what is over a limit or broken.
#![allow(missing_docs, clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

#[path = "common/build.rs"]
mod build;

use std::time::{Duration, Instant};

use build::*;
use bytes::Bytes;
use oxrtc_core::{Codec, CodecParams, Frame};
use oxrtc_flv::{Demuxer, Event, FlvError, Limits, TagDemuxer};

/// Pushes tags one by one, `timestamp` milliseconds after a start.
struct Run {
    demuxer: TagDemuxer,
    start: Instant,
    events: Vec<Event>,
}

impl Run {
    fn new() -> Self {
        Self { demuxer: TagDemuxer::new(Limits::default()), start: Instant::now(), events: Vec::new() }
    }

    fn push(&mut self, kind: u8, timestamp: u32, body: Vec<u8>) -> Result<(), FlvError> {
        let now = self.start + Duration::from_millis(u64::from(timestamp));
        self.demuxer.push_tag(now, kind, timestamp, Bytes::from(body), &mut self.events)
    }

    /// The codecs of each announcement, in order.
    fn announced(&self) -> Vec<Vec<Codec>> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Tracks(t) | Event::TracksChanged(t) => Some(t.iter().map(|t| t.codec).collect()),
                _ => None,
            })
            .collect()
    }

    fn frames(&self) -> Vec<Frame> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Frame(f) => Some(f.clone()),
                _ => None,
            })
            .collect()
    }
}

#[test]
fn reolink_sends_its_audio_header_after_the_first_keyframe() {
    let mut run = Run::new();
    run.push(SCRIPT, 0, metadata(&[("videocodecid", 7.0), ("audiocodecid", 10.0)])).unwrap();
    run.push(VIDEO, 0, avc_header(31)).unwrap();
    run.push(VIDEO, 0, avc_frame(true, 1)).unwrap();
    assert!(run.announced().is_empty(), "the metadata promises sound: it is waited for");
    run.push(AUDIO, 0, aac_header()).unwrap();
    run.push(AUDIO, 64, aac_frame(2)).unwrap();
    assert_eq!(run.announced(), [vec![Codec::H264, Codec::Aac]]);
    // The keyframe held during the wait comes after the announcement.
    let at = run.events.iter().position(|e| matches!(e, Event::Tracks(_))).unwrap();
    assert!(run.events[..at].iter().all(|e| matches!(e, Event::Metadata(_))));
    let frames = run.frames();
    assert_eq!(
        frames.iter().map(|f| (f.track, f.pts, f.keyframe)).collect::<Vec<_>>(),
        [(0, 0, true), (1, 1024, true)]
    );
}

#[test]
fn without_metadata_the_second_track_is_waited_for_five_seconds() {
    // OpenIPC's old firmware: no flags, no metadata, the first video after 3 s.
    let mut run = Run::new();
    run.push(AUDIO, 0, aac_header()).unwrap();
    run.push(AUDIO, 100, aac_frame(1)).unwrap();
    run.push(VIDEO, 3200, avc_header(31)).unwrap();
    assert_eq!(run.announced(), [vec![Codec::Aac, Codec::H264]], "both kinds are there: no more waiting");

    let mut alone = Run::new();
    alone.push(VIDEO, 0, avc_header(31)).unwrap();
    alone.push(VIDEO, 0, avc_frame(true, 1)).unwrap();
    alone.push(VIDEO, 4999, avc_frame(false, 2)).unwrap();
    assert!(alone.announced().is_empty());
    assert_eq!(alone.demuxer.deadline(), Some(alone.start + Duration::from_secs(5)));
    alone.demuxer.tick(alone.start + Duration::from_secs(5), &mut alone.events).unwrap();
    assert_eq!(alone.announced(), [vec![Codec::H264]]);
    assert_eq!(alone.frames().len(), 2);
    assert_eq!(alone.demuxer.deadline(), None);
    // A track that turns up after that is added, with the next index.
    alone.push(AUDIO, 6000, aac_header()).unwrap();
    alone.push(AUDIO, 6000, aac_frame(3)).unwrap();
    assert_eq!(alone.announced()[1], [Codec::H264, Codec::Aac]);
    assert_eq!(alone.frames().last().unwrap().track, 1);
}

#[test]
fn metadata_that_names_one_kind_ends_the_wait_and_dahua_names_no_codec() {
    let mut video_only = Run::new();
    video_only.push(SCRIPT, 0, metadata(&[("videocodecid", 7.0)])).unwrap();
    video_only.push(VIDEO, 0, avc_header(31)).unwrap();
    assert_eq!(video_only.announced(), [vec![Codec::H264]]);

    let mut dahua = Run::new();
    dahua.push(SCRIPT, 0, metadata(&[("width", 1280.0), ("height", 720.0), ("framerate", 25.0)])).unwrap();
    dahua.push(VIDEO, 0, avc_header(31)).unwrap();
    assert_eq!(dahua.announced(), [vec![Codec::H264]]);
}

#[test]
fn a_header_flag_is_believed_over_silent_metadata() {
    let bytes = file(0x05, &[tag(SCRIPT, 0, &metadata(&[("videocodecid", 7.0)])), tag(VIDEO, 0, &avc_header(31))]);
    let mut demuxer = Demuxer::new(Limits::default());
    let mut events = Vec::new();
    demuxer.push(Instant::now(), Bytes::from(bytes), &mut events).unwrap();
    assert!(!events.iter().any(|e| matches!(e, Event::Tracks(_))), "the audio flag is set");
    demuxer.finish(&mut events).unwrap();
    assert!(events.iter().any(|e| matches!(e, Event::Tracks(t) if t.len() == 1)));
    assert!(matches!(events.last(), Some(Event::End)));
}

#[test]
fn video_starts_at_a_keyframe_and_sound_does_not_wait_for_it() {
    let mut run = Run::new();
    run.push(VIDEO, 0, avc_frame(true, 9)).unwrap();
    run.push(VIDEO, 0, avc_header(31)).unwrap();
    run.push(AUDIO, 0, aac_header()).unwrap();
    run.push(VIDEO, 40, avc_frame(false, 1)).unwrap();
    run.push(AUDIO, 40, aac_frame(2)).unwrap();
    run.push(VIDEO, 80, avc_frame(true, 3)).unwrap();
    let frames = run.frames();
    assert_eq!(frames.iter().map(|f| (f.track, f.pts)).collect::<Vec<_>>(), [(1, 640), (0, 7200)]);
    assert_eq!(run.demuxer.counters().frames_before_header, 1);
    assert_eq!(run.demuxer.counters().frames_before_keyframe, 1);
}

#[test]
fn a_repeated_sequence_header_says_nothing_and_a_new_one_waits_for_its_keyframe() {
    let mut run = Run::new();
    run.push(SCRIPT, 0, metadata(&[("videocodecid", 7.0)])).unwrap();
    run.push(VIDEO, 0, avc_header(31)).unwrap();
    run.push(VIDEO, 100_000, avc_frame(true, 1)).unwrap();
    // Written with a timestamp of 0 in mid-stream: it must not move the clock.
    run.push(VIDEO, 0, avc_header(31)).unwrap();
    run.push(VIDEO, 100_040, avc_frame(false, 2)).unwrap();
    assert_eq!(run.announced().len(), 1);
    run.push(VIDEO, 0, avc_header(40)).unwrap();
    run.push(VIDEO, 100_080, avc_frame(false, 3)).unwrap();
    run.push(VIDEO, 100_120, avc_frame(true, 4)).unwrap();
    assert_eq!(run.announced().len(), 2, "the new parameters are announced");
    let Some(Event::TracksChanged(tracks)) = run.events.iter().rev().find(|e| matches!(e, Event::TracksChanged(_)))
    else {
        panic!("no change announced")
    };
    assert!(matches!(&tracks[0].params, CodecParams::H264 { sps, .. } if sps[3] == 40));
    assert_eq!(run.frames().iter().map(|f| f.pts).collect::<Vec<_>>(), [9_000_000, 9_003_600, 9_010_800]);
    assert_eq!(run.demuxer.counters().timestamp_resets, 0);
}

#[test]
fn a_publisher_that_restarts_its_clock_goes_on() {
    let mut run = Run::new();
    run.push(SCRIPT, 0, metadata(&[("videocodecid", 7.0)])).unwrap();
    run.push(VIDEO, 0, avc_header(31)).unwrap();
    run.push(VIDEO, 60_000, avc_frame(true, 1)).unwrap();
    run.push(VIDEO, 0, avc_frame(true, 2)).unwrap();
    run.push(VIDEO, 40, avc_frame(false, 3)).unwrap();
    assert_eq!(run.frames().iter().map(|f| f.pts).collect::<Vec<_>>(), [5_400_000, 5_400_000, 5_403_600]);
    assert_eq!(run.demuxer.counters().timestamp_resets, 1);
}

#[test]
fn a_codec_that_changes_ends_the_stream_for_good() {
    for second in [vec![0x72, 1, 2], aac_header()] {
        let mut run = Run::new();
        run.push(AUDIO, 0, vec![0x82, 1, 2]).unwrap();
        let error = run.push(AUDIO, 20, second).unwrap_err();
        assert!(matches!(error, FlvError::CodecChanged(_)), "{error}");
        assert_eq!(run.push(AUDIO, 40, vec![0x82, 1]), Err(error));
    }
}

#[test]
fn a_refused_codec_is_named_once_and_the_other_track_goes_on() {
    let mut run = Run::new();
    run.push(VIDEO, 0, vec![0x14, 0, 0]).unwrap();
    run.push(VIDEO, 40, vec![0x14, 0, 0]).unwrap();
    run.push(AUDIO, 40, aac_header()).unwrap();
    run.push(AUDIO, 64, aac_frame(1)).unwrap();
    assert_eq!(run.announced(), [vec![Codec::Aac]]);
    let refused: Vec<String> = run
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Refused(r) => Some(r.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(refused, ["unsupported FLV video codec: VP6"]);
    assert_eq!(run.demuxer.counters().refused_frames, 2);
}

#[test]
fn a_stream_of_refused_codecs_alone_is_an_error_that_names_one() {
    let mut run = Run::new();
    run.push(SCRIPT, 0, metadata(&[("videocodecid", 4.0)])).unwrap();
    let error = run.push(VIDEO, 0, vec![0x14, 0, 0]).unwrap_err();
    assert_eq!(error.to_string(), "unsupported FLV video codec: VP6");

    let mut waited = Run::new();
    waited.push(AUDIO, 0, vec![0xB2, 0]).unwrap();
    assert!(waited.demuxer.finish(&mut waited.events).is_err());
}

#[test]
fn several_mp3_frames_in_a_tag_are_each_dated() {
    // MPEG-1 layer III, 128 kbit/s, 44.1 kHz: 417 bytes and 1152 samples.
    let mut one = vec![0xFF, 0xFB, 0x90, 0x00];
    one.resize(417, 0x55);
    let mut body = vec![0x2F];
    body.extend(&one);
    body.extend(&one);
    body.extend([0xFF, 0xFB, 0x90]); // cut: dropped
    let mut run = Run::new();
    run.push(SCRIPT, 0, metadata(&[("audiocodecid", 2.0)])).unwrap();
    run.push(AUDIO, 1000, body).unwrap();
    let frames = run.frames();
    assert_eq!(frames.iter().map(|f| (f.pts, f.data.len())).collect::<Vec<_>>(), [(90_000, 417), (92_351, 417)]);
    assert_eq!(run.demuxer.counters().invalid_frames, 1);
}

#[test]
fn what_is_broken_is_counted_and_dropped() {
    let mut run = Run::new();
    run.push(SCRIPT, 0, vec![0x03, 0xFF]).unwrap();
    run.push(VIDEO, 0, vec![0x17, 0, 0, 0, 0, 2]).unwrap(); // a bad avcC
    run.push(AUDIO, 0, vec![0xAF, 0]).unwrap(); // an empty AudioSpecificConfig
    run.push(VIDEO, 0, avc_header(31)).unwrap();
    run.push(VIDEO, 0, vec![0x17, 1, 0, 0, 0, 0, 0, 0, 9, 0x65]).unwrap(); // lengths do not add up
    run.push(VIDEO, 0, vec![0x17]).unwrap();
    run.push(0x29, 0, vec![1]).unwrap(); // encrypted
    let counters = *run.demuxer.counters();
    assert_eq!((counters.bad_scripts, counters.bad_headers, counters.invalid_frames), (1, 2, 1));
    assert_eq!((counters.short_tags, counters.filtered_tags), (1, 1));
}

#[test]
fn a_reader_that_lost_its_place_gives_up() {
    let limit = Limits::default().max_unknown_tags;
    let mut run = Run::new();
    for _ in 0..limit {
        run.push(3, 0, vec![]).unwrap();
    }
    assert_eq!(run.push(3, 0, vec![]), Err(FlvError::LostSync(limit + 1)));
}

#[test]
fn a_tag_over_the_limit_is_passed_over_without_being_held() {
    let limits = Limits { max_tag_bytes: 1000, ..Limits::default() };
    let huge = tag(VIDEO, 0, &vec![0x27; 1_000_000]);
    let unknown = tag(5, 0, &vec![0; 500_000]);
    let bytes =
        Bytes::from(file(0, &[tag(VIDEO, 0, &avc_header(31)), huge, unknown, tag(VIDEO, 40, &avc_frame(true, 1))]));
    let mut demuxer = Demuxer::new(limits);
    let (mut events, mut held) = (Vec::new(), 0);
    let now = Instant::now();
    for at in (0..bytes.len()).step_by(4096) {
        demuxer.push(now, bytes.slice(at..bytes.len().min(at + 4096)), &mut events).unwrap();
        held = held.max(demuxer.buffered());
    }
    demuxer.finish(&mut events).unwrap();
    assert!(held <= 1000, "{held} bytes held");
    let counters = demuxer.counters();
    assert_eq!((counters.oversize_tags, counters.unknown_tags, counters.previous_size_mismatches), (1, 1, 0));
    assert_eq!(events.iter().filter(|e| matches!(e, Event::Frame(_))).count(), 1);
}

#[test]
fn the_frames_held_for_the_probe_are_bounded_in_bytes_and_in_number() {
    let bytes = Limits { max_probe_bytes: 10, ..Limits::default() };
    let count = Limits { max_probe_frames: 1, ..Limits::default() };
    for limits in [bytes, count] {
        let mut demuxer = TagDemuxer::new(limits);
        let (mut events, now) = (Vec::new(), Instant::now());
        for body in [avc_header(31), avc_frame(true, 1)] {
            demuxer.push_tag(now, VIDEO, 0, Bytes::from(body), &mut events).unwrap();
        }
        assert!(events.is_empty(), "one small frame is held");
        demuxer.push_tag(now, VIDEO, 40, Bytes::from(avc_frame(false, 2)), &mut events).unwrap();
        assert!(matches!(events.first(), Some(Event::Tracks(t)) if t.len() == 1), "announced before the wait was over");
        assert_eq!(events.len(), 3);
    }
}

#[test]
fn a_wrong_previous_tag_size_and_a_long_header_are_taken() {
    let mut bytes = vec![b'F', b'L', b'V', 1, 0, 0, 0, 0, 13, 9, 9, 9, 9, 0, 0, 0, 7];
    bytes.extend(tag(VIDEO, 0, &avc_header(31)));
    let mut demuxer = Demuxer::new(Limits::default());
    let mut events = Vec::new();
    for byte in bytes {
        demuxer.push(Instant::now(), Bytes::from(vec![byte]), &mut events).unwrap();
    }
    demuxer.finish(&mut events).unwrap();
    assert_eq!(demuxer.counters().previous_size_mismatches, 1);
    assert!(events.iter().any(|e| matches!(e, Event::Tracks(_))));
}

#[test]
fn what_is_not_flv_is_refused_and_stays_refused() {
    let mut demuxer = Demuxer::new(Limits::default());
    let mut events = Vec::new();
    let now = Instant::now();
    let error = demuxer.push(now, Bytes::from_static(b"HTTP/1.1 200 OK\r\n"), &mut events).unwrap_err();
    assert_eq!(error, FlvError::BadSignature);
    assert_eq!(demuxer.push(now, Bytes::from_static(b"FLV"), &mut events), Err(error.clone()));
    assert_eq!(demuxer.finish(&mut events), Err(error));

    let mut cut = Demuxer::new(Limits::default());
    cut.push(now, Bytes::from_static(b"FLV\x01"), &mut events).unwrap();
    assert!(matches!(cut.finish(&mut events), Err(FlvError::BadHeader(_))));
}

#[test]
fn a_picture_a_decoder_can_start_at_is_a_keyframe_whatever_the_header_says() {
    // MediaMTX 1.21.3 writes Enhanced RTMP H.265 with no frame type: without
    // this no picture of its stream ever passed the wait for a keyframe.
    let mut run = Run::new();
    run.demuxer.flag(true, false);
    run.push(SCRIPT, 0, metadata(&[("videocodecid", 7.0)])).unwrap();
    run.push(VIDEO, 0, avc_header(31)).unwrap();
    // An IDR picture flagged as an inter frame.
    run.push(VIDEO, 40, vec![0x27, 1, 0, 0, 0, 0, 0, 0, 2, 0x65, 1]).unwrap();
    run.push(VIDEO, 80, avc_frame(false, 2)).unwrap();
    assert_eq!(run.frames().iter().map(|f| f.keyframe).collect::<Vec<_>>(), [true, false]);
}
