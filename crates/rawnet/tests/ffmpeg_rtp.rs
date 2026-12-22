//! `rtp://` against the real thing: FFmpeg 8 pushing H.264 and Opus over UDP at
//! a listening source, read through the hub as a consumer would. Skipped when
//! FFmpeg is absent (a failure where `OXRTC_NO_SKIP` is set, as in CI).
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use common::relay::{Impairment, Relay};
use common::{ffmpeg, free_udp_port, hub, next, probe_sdp, push_args, skip, subscribe};
use oxrtc_core::frame::validate_avcc;
use oxrtc_core::{Codec, CodecParams, Event, MediaKind, SourceState, Stream, Want};
use tokio::process::{Child, Command};

fn start_ffmpeg(args: &[String]) -> Child {
    Command::new(ffmpeg().unwrap()).args(args).kill_on_drop(true).spawn().unwrap()
}

/// What a read of the stream saw.
#[derive(Default, Debug)]
struct Seen {
    video: u64,
    audio: u64,
    keyframes: u64,
    first_is_key: bool,
    tracks: Vec<(MediaKind, Codec)>,
    params_known: bool,
}

/// Reads until `video` pictures and `audio` sound frames came, checking each
/// one: a frame of AVCC, times that never go back, a keyframe first.
async fn read(
    sub: &mut oxrtc_core::Subscription,
    tracks: &mut Vec<oxrtc_core::TrackInfo>,
    video: u64,
    audio: u64,
) -> Seen {
    let mut seen = Seen::default();
    let mut last = [i64::MIN; 2];
    while seen.video < video || seen.audio < audio {
        match next(sub).await {
            Event::Tracks(t) => {
                seen.tracks = t.iter().map(|t| (t.kind, t.codec)).collect();
                seen.params_known = t.iter().any(|t| !matches!(t.params, CodecParams::None));
                *tracks = t.to_vec();
            }
            Event::Discontinuity => {}
            Event::Frame { track, frame } => {
                let info = &tracks[track];
                assert!(frame.pts >= last[track], "pts went back on track {track}");
                last[track] = frame.pts;
                if info.kind == MediaKind::Video {
                    validate_avcc(&frame.data).expect("not AVCC");
                    if seen.video == 0 {
                        seen.first_is_key = frame.keyframe;
                    }
                    seen.keyframes += u64::from(frame.keyframe);
                    seen.video += 1;
                } else {
                    seen.audio += 1;
                }
            }
        }
    }
    seen
}

async fn detail(stream: &Arc<Stream>) -> oxrtc_core::SourceDetail {
    stream.snapshot().sources[0].detail.clone().expect("a running source has a detail")
}

fn encoded(sdp: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sdp)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ffmpeg_pushes_h264_and_opus_described_by_its_own_sdp() {
    let Some(_) = ffmpeg() else { return skip("FFmpeg is not installed") };
    let sdp = probe_sdp(&ffmpeg().unwrap()).await;
    let (video_port, audio_port) = (free_udp_port(), free_udp_port());
    let hub = hub(8);
    let url = format!("rtp://127.0.0.1:{video_port}#audio_port={audio_port}#sdp={}", encoded(&sdp));
    let stream = hub.upsert("push", &[url]).unwrap();
    // Subscribed: the source is bound and has announced its tracks.
    let mut sub = subscribe(&stream, &Want::all()).await;
    let mut tracks = Vec::new();
    let mut ffmpeg = start_ffmpeg(&push_args(video_port, audio_port, 6, false, None));
    let seen = read(&mut sub, &mut tracks, 30, 100).await;
    assert_eq!(seen.tracks, [(MediaKind::Video, Codec::H264), (MediaKind::Audio, Codec::Opus)]);
    assert!(seen.first_is_key, "{seen:?}");
    assert!(seen.keyframes >= 2, "{seen:?}");
    let detail = detail(&stream).await;
    assert_eq!(detail.lost, 0, "{detail:?}");
    assert!(detail.packets > 130, "{detail:?}");
    assert_eq!(detail.protocol.as_deref(), Some("rtp+udp"));
    assert!(detail.peer.as_deref().is_some_and(|p| p.starts_with("127.0.0.1:")), "{detail:?}");
    let _ = ffmpeg.kill().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_shorthand_reads_headers_that_come_in_band() {
    let Some(_) = ffmpeg() else { return skip("FFmpeg is not installed") };
    let (video_port, audio_port) = (free_udp_port(), free_udp_port());
    let hub = hub(8);
    let url = format!("udp+rtp://127.0.0.1:{video_port}#video=h264#audio=opus/97#audio_port={audio_port}");
    let stream = hub.upsert("push", &[url]).unwrap();
    let mut sub = subscribe(&stream, &Want::all()).await;
    let mut tracks = Vec::new();
    let mut ffmpeg = start_ffmpeg(&push_args(video_port, audio_port, 5, true, None));
    let seen = read(&mut sub, &mut tracks, 20, 50).await;
    assert!(seen.first_is_key, "{seen:?}");
    // The parameter sets were in the stream: the track list was re-announced
    // with them.
    let tracks = stream.snapshot().sources[0].tracks.clone();
    assert!(tracks.iter().any(|t| t.codec == Codec::H264 && !matches!(t.params, CodecParams::None)), "{tracks:?}");
    let _ = ffmpeg.kill().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_that_drops_swaps_and_duplicates_costs_pictures_not_the_stream() {
    let Some(_) = ffmpeg() else { return skip("FFmpeg is not installed") };
    let sdp = probe_sdp(&ffmpeg().unwrap()).await;
    let (video_port, audio_port) = (free_udp_port(), free_udp_port());
    let hub = hub(8);
    let url = format!("rtp://127.0.0.1:{video_port}#audio_port={audio_port}#sdp={}", encoded(&sdp));
    let stream = hub.upsert("impaired", &[url]).unwrap();
    let mut sub = subscribe(&stream, &Want::all()).await;
    let mut tracks = Vec::new();
    let impairment = Impairment { drop: 20, swap: 40, duplicate: 20, seed: 0x5eed };
    let relay = Relay::start(format!("127.0.0.1:{video_port}").parse().unwrap(), impairment);
    let audio_relay = Relay::start(format!("127.0.0.1:{audio_port}").parse().unwrap(), impairment);
    let mut ffmpeg = start_ffmpeg(&push_args(relay.port, audio_relay.port, 8, false, None));
    let seen = read(&mut sub, &mut tracks, 40, 150).await;
    assert!(seen.video >= 40 && seen.audio >= 150, "{seen:?}");
    let detail = detail(&stream).await;
    let udp = detail.udp.expect("a UDP source reports its reorder counts");
    let tally = &relay.tally;
    let dropped = tally.dropped.load(std::sync::atomic::Ordering::Relaxed);
    assert!(dropped > 0 && tally.swapped.load(std::sync::atomic::Ordering::Relaxed) > 0);
    // Every swapped packet is put back in order, every duplicate is seen as
    // one, and a lost packet is counted when its gap is given up (the audio
    // relay's drops and the video's together).
    assert!(udp.reordered > 0, "{udp:?}");
    assert!(udp.duplicate > 0, "{udp:?}");
    assert!(detail.lost >= dropped.saturating_sub(5), "lost {} of {dropped} dropped: {detail:?}", detail.lost);
    let _ = ffmpeg.kill().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stranger_cannot_inject_into_a_stream_that_is_playing() {
    let Some(_) = ffmpeg() else { return skip("FFmpeg is not installed") };
    let (video_port, audio_port) = (free_udp_port(), free_udp_port());
    let hub = hub(8);
    let url = format!("rtp://127.0.0.1:{video_port}#video=h264#audio=opus#audio_port={audio_port}");
    let stream = hub.upsert("spoof", &[url]).unwrap();
    let mut sub = subscribe(&stream, &Want::all()).await;
    let mut tracks = Vec::new();
    let mut ffmpeg = start_ffmpeg(&push_args(video_port, audio_port, 6, true, None));
    let _ = read(&mut sub, &mut tracks, 10, 20).await;
    // Another SSRC on the same payload type, from another socket, in a flood.
    let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
    for seq in 0..500_u16 {
        let mut packet = vec![0x80, 96];
        packet.extend_from_slice(&seq.to_be_bytes());
        packet.extend_from_slice(&[0, 0, 0, 1, 0xde, 0xad, 0xbe, 0xef, 0x65, 1, 2, 3]);
        stranger.send_to(&packet, ("127.0.0.1", video_port)).unwrap();
    }
    let seen = read(&mut sub, &mut tracks, 20, 20).await;
    assert!(seen.video >= 20, "the legitimate stream went on: {seen:?}");
    let udp = detail(&stream).await.udp.unwrap();
    assert!(udp.dropped >= 400, "the stranger's packets were counted and dropped: {udp:?}");
    let _ = ffmpeg.kill().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_port_that_is_taken_is_named_and_a_free_one_is_taken_again() {
    let hold = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = hold.local_addr().unwrap().port();
    let hub = hub(8);
    let stream = hub.upsert("busy", &[format!("rtp://127.0.0.1:{port}#video=h264")]).unwrap();
    let _sub = tokio::time::timeout(Duration::from_secs(2), subscribe(&stream, &Want::all())).await;
    let error = loop {
        if let Some(error) = stream.snapshot().sources[0].last_error.clone() {
            break error;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(error.contains(&port.to_string()), "{error}");
    drop(hold);
    let mut sub = subscribe(&stream, &Want::all()).await;
    assert!(matches!(next(&mut sub).await, Event::Tracks(_)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sockets_of_every_source_together_are_bounded() {
    let hub = hub(1);
    let one = hub.upsert("one", &[format!("rtp://127.0.0.1:{}#video=h264", free_udp_port())]).unwrap();
    let _held = subscribe(&one, &Want::all()).await;
    let two = hub.upsert("two", &[format!("rtp://127.0.0.1:{}#video=h264", free_udp_port())]).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), subscribe(&two, &Want::all())).await;
    let error = loop {
        if let Some(error) = two.snapshot().sources[0].last_error.clone() {
            break error;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(error.contains("listeners"), "{error}");
    assert!(!matches!(two.snapshot().sources[0].state, SourceState::Running));
}
