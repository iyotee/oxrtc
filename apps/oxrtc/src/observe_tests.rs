#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use oxrtc_core::ConsumerClass;

fn consumer(id: u64, kind: &str, bytes: u64, frames: u64, dropped: u64) -> ConsumerSnapshot {
    ConsumerSnapshot {
        id,
        kind: kind.to_owned(),
        remote: Some("10.0.0.5:4000".to_owned()),
        user_agent: None,
        class: ConsumerClass::default(),
        frames,
        bytes,
        dropped,
        talk: None,
        protocol: None,
        url: None,
    }
}

fn stream(name: &str, consumers: Vec<ConsumerSnapshot>) -> StreamSnapshot {
    StreamSnapshot { name: name.to_owned(), sources: Vec::new(), consumers }
}

#[test]
fn the_totals_grow_with_the_readers_and_never_fall_when_one_leaves() {
    let mut tally = Tally::default();
    tally.add(&stream("cam", vec![consumer(1, "rtsp", 100, 10, 1), consumer(2, "webrtc/whep", 50, 5, 0)]));
    assert_eq!(tally.of("cam").bytes, 150);
    tally.add(&stream("cam", vec![consumer(1, "rtsp", 400, 40, 3), consumer(2, "webrtc/whep", 80, 8, 0)]));
    assert_eq!((tally.of("cam").bytes, tally.of("cam").frames, tally.of("cam").dropped), (480, 48, 3));
    // The first reader leaves: what it delivered stays counted.
    tally.add(&stream("cam", vec![consumer(2, "webrtc/whep", 90, 9, 0)]));
    assert_eq!(tally.of("cam").bytes, 490);
    // A new reader with the same id after a gap starts from nothing, not from its predecessor's count.
    tally.add(&stream("cam", vec![consumer(1, "rtsp", 20, 2, 0), consumer(2, "webrtc/whep", 90, 9, 0)]));
    assert_eq!(tally.of("cam").bytes, 510);
    // A stream that is gone is forgotten, with its readers.
    tally.keep(&["other".to_owned()]);
    assert_eq!(tally.of("cam").bytes, 0);
    assert!(tally.seen.is_empty());
}

#[test]
fn the_servers_own_consumers_deliver_to_nobody_and_are_not_counted() {
    let mut tally = Tally::default();
    tally.add(&stream(
        "cam",
        vec![consumer(1, "preload", 900, 90, 0), consumer(2, "rtsp", 100, 10, 0), consumer(3, "probe", 50, 5, 0)],
    ));
    assert_eq!((tally.of("cam").bytes, tally.of("cam").frames), (100, 10), "one viewer, one viewer's bytes");
    for kind in ["rtsp", "webrtc", "webrtc/whep", "mp4", "mjpeg", "mse", "still", "ts", "hls"] {
        assert!(!internal(kind), "{kind}");
    }
    assert!(internal("preload") && internal("probe") && internal("internal"));
}

#[test]
fn only_the_kinds_mediamtx_has_a_reader_type_for_are_listed_as_its_sessions() {
    assert_eq!(reader_of("rtsp"), Some((Section::RtspSession, "rtspSession")));
    assert_eq!(reader_of("webrtc/whep"), Some((Section::WebrtcSession, "webRTCSession")));
    assert_eq!(reader_of("webrtc"), Some((Section::WebrtcSession, "webRTCSession")));
    for other in ["mp4", "mjpeg", "mse", "preload", "probe", "still", "internal", "hls", ""] {
        assert_eq!(reader_of(other), None, "{other}");
    }
    let session = record("cam", &consumer(7, "rtsp", 10, 2, 1)).unwrap();
    assert_eq!((session.id.as_str(), session.path.as_str(), session.state.as_str()), ("cam-7", "cam", "read"));
    assert_eq!(session.remote_addr, "10.0.0.5:4000");
    assert!(record("cam", &consumer(8, "mp4", 0, 0, 0)).is_none());
}
