//! The sender's own decisions, without a peer.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::Codec;
use str0m::format::{Codec as RtcCodec, CodecSpec, FormatParams, PayloadParams};
use str0m::media::{Frequency, Mid};

use super::*;

/// A negotiated sound line taking Opus.
fn sound_line() -> Output {
    let spec = CodecSpec {
        codec: RtcCodec::Opus,
        clock_rate: Frequency::FORTY_EIGHT_KHZ,
        channels: Some(2),
        format: FormatParams::default(),
    };
    Output { mid: Mid::from("1"), kind: MediaKind::Audio, params: vec![PayloadParams::new(111.into(), None, spec)] }
}

/// A camera's picture and sound, the session connected `since` ago, and a
/// frame of each track that entered `age` ago.
fn connected(outputs: Vec<Output>, since: Duration, age: Duration) -> (Sender, Frame, Frame) {
    connected_with(outputs, since, age, Playout::default())
}

fn connected_with(outputs: Vec<Output>, since: Duration, age: Duration, playout: Playout) -> (Sender, Frame, Frame) {
    let tracks = [TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Opus, 48_000, 2)];
    let mut sender = Sender::new(outputs, &tracks, playout);
    let now = tokio::time::Instant::now();
    sender.connected = Some(now - since);
    let frame =
        |track| Frame { track, pts: 0, dts: None, keyframe: true, received: now - age, data: Bytes::from_static(b"x") };
    (sender, frame(0), frame(1))
}

const SECOND: Duration = Duration::from_secs(1);
const LONGER: Duration = Duration::from_secs(2);
const SHORTER: Duration = Duration::from_millis(500);

#[test]
fn the_sound_from_before_the_connection_is_stale_and_the_picture_is_not() {
    let (sender, picture, sound) = connected(vec![sound_line()], SECOND, LONGER);
    assert!(sender.stale(1, &sound), "the sound that entered before the connection");
    assert!(!sender.stale(0, &picture), "the picture that waited is sent");
    let (sender, picture, sound) = connected(vec![sound_line()], SECOND, SHORTER);
    assert!(!sender.stale(1, &sound), "the sound that entered since the connection");
    assert!(!sender.stale(0, &picture));
}

#[test]
fn nothing_is_stale_before_the_connection() {
    let (mut sender, picture, sound) = connected(vec![sound_line()], SECOND, LONGER);
    sender.connected = None;
    assert!(!sender.stale(1, &sound) && !sender.stale(0, &picture));
}

/// A viewer that asked for the picture alone: the camera's sound has no
/// media line, nothing of it is held back, and the session's last log line
/// does not count sound it never had (`stale_sound`).
#[test]
fn a_sound_track_the_session_does_not_send_is_not_counted() {
    let (sender, _, sound) = connected(Vec::new(), SECOND, LONGER);
    assert!(sender.tracks[1].target.is_none(), "no media line takes the sound");
    assert!(!sender.stale(1, &sound));
    assert!(!sender.stale(7, &sound), "a track the session does not know");
}

/// The session's last log line says how long the sound was held on average
/// (`sound_hold_mean_ms`), beside the longest: the mean is what the sound's
/// path costs, and in lip sync the picture's too (W1b review: the longest
/// read the 40 ms bound in every L01 run, the mean 38 ms).
#[test]
fn the_mean_hold_is_the_holds_of_the_sound_placed_over_their_count() {
    let paced = Playout { pace_sound: true, ..Playout::default() };
    let (mut sender, _, _) = connected_with(vec![sound_line()], SECOND, SHORTER, paced);
    assert_eq!(sender.sound_hold_mean(), Duration::ZERO, "nothing placed");
    let start = tokio::time::Instant::now();
    // Pairs of 20 ms frames every 40 ms: the first frame waits for nothing,
    // every later one is held 20 ms (the pair's second frame that came early).
    for n in 0..20u32 {
        let frame = Arc::new(Frame {
            track: 1,
            pts: i64::from(n) * 960,
            dts: None,
            keyframe: false,
            received: start + Duration::from_millis(u64::from(n / 2) * 40),
            data: Bytes::from_static(b"x"),
        });
        assert!(sender.hold(1, &frame), "a sound track paced");
    }
    assert_eq!(sender.sound_hold, Duration::from_millis(20));
    assert_eq!(sender.sound_hold_mean(), Duration::from_millis(19), "19 holds of 20 ms and one of 0, over 20");
}

/// Unpaced (the default), a sound frame on time is the caller's to write at
/// once, and one a stall kept back beyond the bound is taken and counted.
#[test]
fn unpaced_the_bound_still_judges_the_sound() {
    let (mut sender, _, _) = connected(vec![sound_line()], SECOND, SHORTER);
    let start = tokio::time::Instant::now();
    let frame = |n: i64, at_ms: u64| {
        Arc::new(Frame {
            track: 1,
            pts: n * 960,
            dts: None,
            keyframe: false,
            received: start + Duration::from_millis(at_ms),
            data: Bytes::from_static(b"x"),
        })
    };
    for n in 0..50 {
        assert!(!sender.hold(1, &frame(n, u64::try_from(n).unwrap() * 20)), "frame {n} on time: written now");
    }
    // Frame 50 was due at 1000 ms and comes at 1600: 600 ms behind, beyond 400.
    assert!(sender.hold(1, &frame(50, 1600)), "late: taken, not written");
    assert_eq!(sender.late_sound, 1);
    assert_eq!(sender.held.len(), 0, "nothing waits");
    assert_eq!(sender.sound_hold_mean(), Duration::ZERO, "nothing held");
    // Without a bound and unpaced, the session has no clock at all.
    let off = Playout { sound_late_max: None, ..Playout::default() };
    let (mut sender, _, _) = connected_with(vec![sound_line()], SECOND, SHORTER, off);
    assert!(!sender.hold(1, &frame(50, 1600)));
}

/// A negotiated picture line taking H.264 (packetization mode 1).
fn picture_line() -> Output {
    let spec = CodecSpec {
        codec: RtcCodec::H264,
        clock_rate: Frequency::NINETY_KHZ,
        channels: None,
        format: FormatParams { packetization_mode: Some(1), ..FormatParams::default() },
    };
    Output { mid: Mid::from("0"), kind: MediaKind::Video, params: vec![PayloadParams::new(96.into(), None, spec)] }
}

fn picture_request() -> str0m::media::KeyframeRequest {
    str0m::media::KeyframeRequest { mid: Mid::from("0"), rid: None, kind: str0m::media::KeyframeRequestKind::Pli }
}

/// W3: a viewer that asks for a keyframe when the camera's next one is due
/// within a second is answered by that keyframe - nothing replayed, and the
/// picture stops until it (what would be sent before cannot be decoded); a
/// camera whose interval is not known yet, or long, is replayed (R24).
#[test]
fn a_keyframe_request_is_left_to_a_camera_whose_keyframe_is_near() {
    let (mut sender, _, _) = connected(vec![picture_line()], SECOND, SHORTER);
    assert!(sender.tracks[0].target.is_some(), "the line takes the picture");
    let now = Instant::now();
    // One keyframe seen: the interval is not known, the group is replayed.
    sender.tracks[0].keys.saw(0, true);
    assert!(sender.tracks[0].admit(true));
    sender.keyframe_request(&picture_request(), now);
    assert!(sender.replays.take(now), "replayed");
    // A keyframe a second (90 kHz), the latest frame 0.6 s into its group:
    // the next one is 0.4 s away.
    sender.tracks[0].keys.saw(90_000, true);
    sender.tracks[0].keys.saw(90_000 + 54_000, false);
    let later = now + Duration::from_secs(3);
    sender.keyframe_request(&picture_request(), later);
    assert!(!sender.replays.take(later), "not replayed");
    assert_eq!((sender.replays.requested, sender.replays.declined), (2, 1));
    assert!(!sender.tracks[0].admit(false), "the picture waits for the camera's keyframe");
    assert!(sender.tracks[0].admit(true));
    // A long group (10 s): the request far from its end is replayed again.
    sender.tracks[0].keys.saw(990_000, true);
    sender.tracks[0].keys.saw(990_000 + 90_000, false);
    sender.keyframe_request(&picture_request(), later);
    assert!(sender.replays.take(later));
    assert!(sender.tracks[0].admit(false), "the picture goes on until the replay");
}

/// W3 review: a source whose keyframe step was short and whose next group
/// is long (a restart mid-group, a keyframe at a change of scene) left every
/// request of that group to a keyframe that was not coming - the clock read
/// it "due now" - and the picture stopped for the rest of the group, the
/// browser asking again meanwhile. Past a quarter of its step late,
/// the request is replayed, as R24.
#[test]
fn a_request_after_a_keyframe_that_did_not_come_is_replayed() {
    let (mut sender, _, _) = connected(vec![picture_line()], SECOND, SHORTER);
    let now = Instant::now();
    sender.tracks[0].keys.saw(0, true);
    sender.tracks[0].keys.saw(90_000, true);
    assert!(sender.tracks[0].admit(true));
    // 2 s into a group the step said would last 1 s.
    sender.tracks[0].keys.saw(90_000 + 180_000, false);
    sender.keyframe_request(&picture_request(), now);
    assert_eq!(sender.replays.declined, 0, "not left to the camera");
    assert!(sender.replays.take(now), "replayed");
    assert!(sender.tracks[0].admit(false), "the picture goes on until the replay");
}

/// A request for a media line that does not carry the picture is ignored.
#[test]
fn a_keyframe_request_for_the_sound_line_changes_nothing() {
    let (mut sender, _, _) = connected(vec![picture_line(), sound_line()], SECOND, SHORTER);
    let request = str0m::media::KeyframeRequest { mid: Mid::from("1"), ..picture_request() };
    sender.keyframe_request(&request, Instant::now());
    assert_eq!(sender.replays.requested, 0);
}

/// W1c (D30): with lip sync on, a session that sends a sound dates its
/// picture `Playout::sound_lag` before it arrived, which a browser reads as
/// the sound dated that much after the picture; the sound keeps its arrival.
/// Nothing is moved with lip sync off, for a session with no sound, or at
/// zero; and never more than 40 ms, whatever is asked.
#[test]
fn the_picture_is_dated_before_its_arrival_by_the_sound_lag() {
    let lag = Duration::from_millis(30);
    let with = |sound_lag, lip_sync| Playout { sound_lag, lip_sync, ..Playout::default() };
    let lead = |outputs, playout| connected_with(outputs, SECOND, SHORTER, playout).0.picture_lead;
    let both = || vec![picture_line(), sound_line()];
    assert_eq!(lead(both(), with(lag, true)), lag);
    assert_eq!(lead(both(), with(Duration::ZERO, true)), Duration::ZERO, "0: dated when they arrived");
    assert_eq!(lead(both(), with(lag, false)), Duration::ZERO, "lip sync off: nothing is held for the sound");
    assert_eq!(lead(vec![picture_line()], with(lag, true)), Duration::ZERO, "no sound sent: nothing to be behind");
    assert_eq!(lead(both(), with(SECOND, true)), crate::MAX_SOUND_LAG, "never more than the owner allowed");
    assert_eq!(crate::MAX_SOUND_LAG, Duration::from_millis(40), "the most the owner's answer allows");

    let arrived = Instant::now();
    assert_eq!(dated(MediaKind::Video, arrived, lag), arrived.checked_sub(lag).unwrap());
    assert_eq!(dated(MediaKind::Audio, arrived, lag), arrived, "the sound is dated when it arrived");
    assert_eq!(dated(MediaKind::Video, arrived, Duration::ZERO), arrived);

    // A source that comes back without its sound: the new track list has
    // nothing for the picture to be dated against.
    let (mut sender, _, _) = connected_with(both(), SECOND, SHORTER, with(lag, true));
    assert_eq!(sender.picture_lead, lag);
    assert!(sender.set_tracks(&[TrackInfo::video(Codec::H264)]));
    assert_eq!(sender.picture_lead, Duration::ZERO);
}
