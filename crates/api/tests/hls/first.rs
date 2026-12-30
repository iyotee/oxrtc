//! The first HLS picture (D47, the owner's option (c)): a session's first
//! keyframe is a segment of its own, complete at once, and the segment being
//! written starts at that same keyframe again. A module of `hls.rs`, its
//! setup and requests.

use std::time::{Duration, Instant};

use axum::http::StatusCode;
use oxrtc_api::HlsLimits;

use super::{get, open, segments, setup, tag};

/// A camera with 6.4 s groups of pictures nobody reads: its first playlist
/// lists the first keyframe alone (a picture's length) within a fraction of
/// a second, and the segment after it starts with the same bytes, a keyframe.
/// Before, the first segment ran to the second keyframe: the first playlist
/// was answered 6.4 s after the first picture, which hls.js and FFmpeg
/// waited for (D2: 5.2 s to hls.js's first picture against go2rtc's 3.1).
#[tokio::test(flavor = "multi_thread")]
async fn a_long_gop_camera_s_first_keyframe_is_listed_at_once_and_starts_the_next_segment_again() {
    for (form, query, ext) in [("fMP4", "src=long&mp4", "m4s"), ("MPEG-TS", "src=long", "ts")] {
        let (router, _hub) = setup(HlsLimits::default());
        let (id, _) = open(&router, query).await;
        let started = Instant::now();
        let first = get(&router, &format!("/api/hls/playlist.m3u8?id={id}"), false).await;
        let took = started.elapsed();
        assert_eq!(first.status, StatusCode::OK, "{form}");
        let text = first.text();
        assert!(took < Duration::from_secs(2), "{form}: the first playlist after {took:?}: {text}");
        assert_eq!(segments(&text, ext), [0], "{form}: {text}");
        let extinf = text.lines().find_map(|l| l.strip_prefix("#EXTINF:")).unwrap();
        assert_eq!(extinf, "0.040,", "{form}: one picture's length");
        assert!(text.contains("#EXT-X-INDEPENDENT-SEGMENTS\n"), "{form}: every segment starts at a keyframe");
        assert!(tag(&text, "#EXT-X-PART-INF").is_some(), "{form}");
        // Segment 1, being written, lists its parts from that keyframe on.
        let parts: Vec<&str> = text.lines().filter(|l| l.contains("&n=1&p=")).collect();
        assert!(parts.first().is_some_and(|p| p.ends_with(",INDEPENDENT=YES")), "{form}: {text}");
        let alone = get(&router, &format!("/api/hls/segment.{ext}?id={id}&n=0"), false).await;
        let again = get(&router, &format!("/api/hls/segment.{ext}?id={id}&n=1&p=0"), false).await;
        assert_eq!((alone.status, again.status), (StatusCode::OK, StatusCode::OK), "{form}");
        if ext == "m4s" {
            assert!(!alone.body.is_empty() && again.body.starts_with(&alone.body), "{form}: the same keyframe first");
        } else {
            // The same packets but their continuity counters, moved back so
            // that the two read in turn run on (FFmpeg: "Packet corrupt").
            assert_eq!(alone.body.len(), again.body.len().min(alone.body.len()), "{form}");
            let differ = alone.body.iter().zip(&again.body).enumerate().filter(|(_, (a, b))| a != b);
            assert!(differ.clone().all(|(i, _)| i % 188 == 3), "{form}: only the counters differ");
            assert!(differ.count() > 0, "{form}: the counters were moved back");
            let both = [alone.body.clone(), again.body.clone()].concat();
            assert!(oxrtc_mpegts::reader::read(&both).is_ok(), "{form}: one stream with its counters running on");
        }
    }
}

/// A reader that has read that first picture and asks for the list again, with
/// no blocking directive, is answered once there is something new: FFmpeg 6.1
/// ends its input after three lists with nothing new, some two seconds, and a
/// 6.4 s group of pictures takes longer. One that has not read it yet is
/// answered at once, as before.
#[tokio::test(flavor = "multi_thread")]
async fn a_reader_past_the_first_picture_is_given_the_list_once_it_has_the_next_segment() {
    let (router, _hub) = setup(HlsLimits::default());
    let (id, _) = open(&router, "src=long&mp4").await;
    let list = format!("/api/hls/playlist.m3u8?id={id}");
    for _ in 0..2 {
        let asked = Instant::now();
        let text = get(&router, &list, false).await.text();
        assert!(asked.elapsed() < Duration::from_secs(2), "the picture not read yet: {:?}", asked.elapsed());
        assert_eq!(segments(&text, "m4s"), [0], "{text}");
    }
    assert_eq!(get(&router, &format!("/api/hls/segment.m4s?id={id}&n=0"), false).await.status, StatusCode::OK);
    let text = get(&router, &list, false).await.text();
    assert_eq!(segments(&text, "m4s"), [0, 1], "{text}");
}

/// MPEG-TS with sound: the first segment of its own holds the keyframe and a
/// sound frame (hls.js makes its buffers from the tracks a TS segment holds),
/// and that sound frame is in no other segment.
#[tokio::test(flavor = "multi_thread")]
async fn an_mpeg_ts_first_keyframe_alone_holds_a_sound_frame() {
    let (router, _hub) = setup(HlsLimits::default());
    let (id, _) = open(&router, "src=live_sound").await;
    let first = get(&router, &format!("/api/hls/playlist.m3u8?id={id}"), false).await;
    // (Answered once a group of the camera's own is complete when the open
    // segment's first part holds no sound: `Window::first_playlist_ready`.)
    assert_eq!(segments(&first.text(), "ts").first(), Some(&0), "{}", first.text());
    let alone = get(&router, &format!("/api/hls/segment.ts?id={id}&n=0"), false).await;
    let read = oxrtc_mpegts::reader::read(&alone.body).unwrap();
    let video: Vec<_> = read.pes.iter().filter(|p| p.pid == 0x100).collect();
    let sound: Vec<_> = read.pes.iter().filter(|p| p.pid == 0x101).collect();
    assert_eq!((video.len(), sound.len()), (1, 1), "a keyframe and a sound frame");
    assert!(video[0].random_access);
    let again = get(&router, &format!("/api/hls/segment.ts?id={id}&n=1&p=0"), false).await;
    let read = oxrtc_mpegts::reader::read(&again.body).unwrap();
    let first_video = read.pes.iter().find(|p| p.pid == 0x100).unwrap();
    assert!(first_video.random_access, "segment 1 starts at the same keyframe");
    assert!(read.pes.iter().filter(|p| p.pid == 0x101).all(|p| p.pts != sound[0].pts), "the sound frame once");
    // Read in turn, the two segments are one stream: the counters run on.
    let whole = get(&router, &format!("/api/hls/segment.ts?id={id}&n=1"), false).await;
    assert!(oxrtc_mpegts::reader::read(&[alone.body.clone(), whole.body].concat()).is_ok());
}

/// DASH addresses a segment by its start: its sessions have no first segment
/// of their own, which would start where the next one does.
#[tokio::test(flavor = "multi_thread")]
async fn a_dash_session_s_segments_each_start_at_their_own_time() {
    let (router, _hub) = setup(HlsLimits::default());
    let mpd = get(&router, "/api/stream.mpd?src=video", true).await;
    assert_eq!(mpd.status, StatusCode::OK, "{}", mpd.text());
    let text = mpd.text();
    let starts: Vec<&str> = text.lines().filter_map(|l| l.trim().strip_prefix("<S t=\"")).collect();
    let times: Vec<&str> = starts.iter().filter_map(|s| s.split('"').next()).collect();
    let mut unique = times.clone();
    unique.dedup();
    assert!(!times.is_empty() && unique == times, "{times:?}");
    let first: u64 = starts[0].split("d=\"").nth(1).and_then(|d| d.split('"').next()).unwrap().parse().unwrap();
    assert!(first >= 1000, "the first segment is a group of pictures, not a keyframe alone: {first} ms");
}
