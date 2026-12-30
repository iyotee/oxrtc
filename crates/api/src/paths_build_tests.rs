use std::time::Duration;

use oxrtc_core::gap::GapCause;
use oxrtc_core::info::GapSnapshot;
use oxrtc_core::queue::ConsumerClass;
use oxrtc_core::{Codec, PublisherSnapshot, TrackInfo};

use super::*;

fn source(url: &str, state: SourceState, tracks: Vec<TrackInfo>) -> SourceSnapshot {
    SourceSnapshot {
        url: url.into(),
        state,
        tracks,
        track_frames: vec![],
        frames: 0,
        bytes: 0,
        rejected: 0,
        demand: 0,
        failures: 0,
        last_error: None,
        last_frame_age: None,
        reads: None,
        talk: None,
        detail: None,
        publisher: None,
        gap: None,
    }
}

fn consumer(id: u64, kind: &str, bytes: u64) -> ConsumerSnapshot {
    ConsumerSnapshot {
        id,
        kind: kind.into(),
        remote: None,
        user_agent: None,
        class: ConsumerClass::Live,
        frames: 0,
        bytes,
        dropped: 0,
        talk: None,
        protocol: None,
        url: None,
    }
}

fn stream(sources: Vec<SourceSnapshot>, consumers: Vec<ConsumerSnapshot>) -> StreamSnapshot {
    StreamSnapshot { name: "cam".into(), sources, consumers }
}

#[test]
fn a_camera_that_delivers_is_available_online_and_has_its_tracks() {
    let mut running = source(
        "rtsp://***@10.0.0.2/stream",
        SourceState::Running,
        vec![TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Aac, 44_100, 2)],
    );
    running.bytes = 1_000;
    running.rejected = 2;
    let path = item(&stream(vec![running], vec![consumer(1, "rtsp", 400), consumer(2, "webrtc", 50)]), "cam");
    assert!(path.ready && path.available && path.online);
    assert_eq!(path.source, Some(PathSource { kind: "rtspSource".into(), id: String::new() }));
    assert_eq!(path.tracks, ["H264", "MPEG-4 Audio"]);
    assert_eq!(path.tracks2.len(), 2);
    assert_eq!((path.inbound_bytes, path.bytes_received), (1_000, 1_000));
    assert_eq!((path.outbound_bytes, path.bytes_sent), (450, 450));
    assert_eq!(path.inbound_frames_in_error, 2);
    let kinds: Vec<_> = path.readers.iter().map(|r| r.kind.as_str()).collect();
    assert_eq!(kinds, ["rtspSession", "webRTCSession"], "sorted by type");
    assert_eq!((path.ready_time, path.available_time, path.online_time), (None, None, None));
}

#[test]
fn a_configured_source_nobody_has_started_is_online_not_available() {
    // The golden `idle` of MediaMTX 1.21.3: `online: true`, `available: false`,
    // `source: {type: rtspSource, id: ""}`, no track, no reader, zeros.
    let mut idle = source("rtsp://***@10.0.0.2/stream", SourceState::Idle, vec![TrackInfo::video(Codec::H264)]);
    idle.bytes = 77;
    let path = item(&stream(vec![idle], vec![]), "cam");
    assert!(!path.available && path.online);
    assert_eq!(path.source.as_ref().map(|s| s.kind.as_str()), Some("rtspSource"));
    assert!(path.tracks.is_empty() && path.tracks2.is_empty() && path.readers.is_empty());
    assert_eq!((path.inbound_bytes, path.outbound_bytes, path.bytes_received), (0, 0, 0));
}

#[test]
fn a_publisher_entry_is_offline_until_a_client_publishes() {
    let idle = item(&stream(vec![source("publisher:", SourceState::Idle, vec![])], vec![]), "cam");
    assert!(!idle.online && !idle.available);
    assert_eq!(idle.source, None);
    let mut held = source("publisher:", SourceState::Publishing, vec![TrackInfo::video(Codec::H264)]);
    held.publisher = Some(PublisherSnapshot {
        protocol: "rtmp",
        remote: Some("127.0.0.1:50000".into()),
        user: None,
        transient: false,
        age: Duration::from_secs(3),
    });
    let live = item(&stream(vec![held], vec![]), "cam");
    assert!(live.online && live.available);
    let source = live.source.unwrap();
    assert_eq!(source.kind, "rtmpConn");
    assert_eq!(source.id, uuid("cam", 0));
}

#[test]
fn a_publisher_entry_with_a_fallback_source_shows_the_fallback_while_nobody_publishes() {
    let path = item(
        &stream(
            vec![
                source("publisher:", SourceState::Idle, vec![]),
                source("rtmp://***@h/live", SourceState::Idle, vec![]),
            ],
            vec![],
        ),
        "cam",
    );
    assert_eq!(path.source.map(|s| s.kind), Some("rtmpSource".to_owned()));
}

#[test]
fn the_running_source_is_the_one_shown_and_a_stream_with_no_source_has_none() {
    let path = item(
        &stream(
            vec![
                source("ffmpeg:cam#video=h264", SourceState::Idle, vec![]),
                source("webrtc://x", SourceState::Running, vec![TrackInfo::video(Codec::H264)]),
            ],
            vec![],
        ),
        "cam",
    );
    assert_eq!(path.source.map(|s| s.kind), Some("webRTCSource".to_owned()));
    let none = item(&stream(vec![], vec![]), "cam");
    assert!(!none.online && none.source.is_none() && none.tracks2.is_empty());
}

#[test]
fn source_schemes_without_a_word_of_mediamtxs_are_named_after_the_scheme() {
    assert_eq!(source_type("ffmpeg"), "ffmpegSource");
    assert_eq!(source_type("onvif"), "onvifSource");
    assert_eq!(source_type("rtsps"), "rtspSource");
    assert_eq!(source_type("rpicam"), "rpiCameraSource");
    assert_eq!(source_type("we!rd"), "werdSource");
}

#[test]
fn readers_are_mapped_hidden_or_named_and_their_ids_are_stable_uuids() {
    let path = item(
        &stream(
            vec![source("rtsp://***@h/s", SourceState::Running, vec![TrackInfo::video(Codec::H264)])],
            vec![
                consumer(3, "webrtc/whep", 0),
                consumer(4, "hls/mpegts", 0),
                consumer(5, "mp4", 0),
                consumer(6, "probe", 0),
                consumer(7, "preload", 0),
                consumer(8, "talk/ws", 0),
                consumer(9, "rtsp", 0),
            ],
        ),
        "cam",
    );
    let kinds: Vec<_> = path.readers.iter().map(|r| r.kind.as_str()).collect();
    assert_eq!(kinds, ["hlsSession", "mp4Session", "rtspSession", "webRTCSession"]);
    for reader in &path.readers {
        assert_eq!(reader.id.len(), 36, "{}", reader.id);
        assert_eq!(reader.id.as_bytes().get(14), Some(&b'4'), "version 4: {}", reader.id);
        assert!(matches!(reader.id.as_bytes().get(19), Some(b'8' | b'9' | b'a' | b'b')), "variant: {}", reader.id);
    }
    assert_eq!(uuid("cam", 9), uuid("cam", 9));
    assert_ne!(uuid("cam", 9), uuid("cam", 10));
    assert_ne!(uuid("cam", 9), uuid("other", 9));
}

fn slated(state: SourceState, cause: GapCause) -> SourceSnapshot {
    let mut source = source("rtsp://***@10.0.0.2/stream", state, vec![TrackInfo::video(Codec::H264)]);
    source.gap = Some(GapSnapshot { active: true, cause, since: None, frames: 3, bytes: 300, runs: 1, forced: None });
    source
}

/// MediaMTX's `alwaysAvailable` path whose camera is away: the offline
/// segment is readable (`available`, `ready`, its tracks) and the path is
/// not `online` (`path.go`, `isAvailable` and `isOnline`).
#[test]
fn a_slate_standing_in_is_available_and_not_online() {
    let away = slated(SourceState::Retrying { attempt: 1, error: "no route".into() }, GapCause::Away);
    let path = item(&stream(vec![away], vec![consumer(1, "rtsp", 400)]), "cam");
    assert!(path.ready && path.available, "the slate is readable");
    assert!(!path.online, "the camera is away");
    assert_eq!(path.tracks, ["H264"]);
    assert_eq!(path.outbound_bytes, 400);
}

#[test]
fn a_maintenance_slate_on_a_camera_that_delivers_keeps_it_online() {
    let forced = slated(SourceState::Running, GapCause::Forced);
    let path = item(&stream(vec![forced], vec![]), "cam");
    assert!(path.available && path.online);
}
