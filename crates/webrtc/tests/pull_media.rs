//! The client engine's reception of media on the real path (F29 WP2): a
//! str0m peer plays a WebRTC camera that sends a real FFmpeg H.264 clip with
//! one keyframe every few seconds (and a new one the moment it is asked), the
//! engine pulls it joining in the middle of a group of pictures, and what it
//! publishes is decoded by FFmpeg with `-xerror`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use common::pulled::{loopback_config, pulled};
use common::*;
use oxrtc_core::peer::PeerConnector;
use oxrtc_core::{CancellationToken, Event};
use oxrtc_webrtc::WebRtcClient;
use str0m::change::SdpAnswer;
use str0m::media::{Direction, Frequency, MediaKind as RtcKind, MediaTime};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Input, Output, RtcConfig};
use tokio::io::AsyncWriteExt;
use tokio::net::UdpSocket;
use tokio::process::Command;

const START: [u8; 4] = [0, 0, 0, 1];
const FPS: u64 = 25;
static CLIPS: AtomicU64 = AtomicU64::new(0);

/// A real clip of `seconds` with one keyframe at its start only, split into
/// access units (Annex B, each starting at its delimiter).
async fn clip(seconds: u64) -> Option<Vec<Vec<u8>>> {
    let ffmpeg = ffmpeg_path();
    if !ffmpeg.exists() {
        skip("no ffmpeg");
        return None;
    }
    let dir = std::env::temp_dir().join(format!(
        "oxrtc-media-{}-{}",
        std::process::id(),
        CLIPS.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("clip.h264");
    let status = Command::new(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25"])
        .args(["-t", &seconds.to_string(), "-c:v", "libx264", "-bf", "0", "-refs", "1", "-g", "10000"])
        .args(["-pix_fmt", "yuv420p", "-x264-params", "aud=1:scenecut=0", "-f", "h264"])
        .arg(&out)
        .kill_on_drop(true)
        .status()
        .await
        .unwrap();
    assert!(status.success());
    let data = std::fs::read(&out).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let mut starts = Vec::new();
    for at in 0..data.len().saturating_sub(5) {
        if data[at..at + 4] == START && data[at + 4] & 0x1f == 9 {
            starts.push(at);
        }
    }
    starts.push(data.len());
    let units: Vec<Vec<u8>> = starts.windows(2).map(|w| data[w[0]..w[1]].to_vec()).collect();
    assert!(units.len() as u64 >= seconds * FPS - 2, "{} units", units.len());
    Some(units)
}

/// Whether a unit carries an IDR picture.
fn is_idr(unit: &[u8]) -> bool {
    (0..unit.len().saturating_sub(4)).any(|at| unit[at..at + 3] == [0, 0, 1] && unit[at + 3] & 0x1f == 5)
}

/// A camera that offers one sending H.264 line. Connected, it sends the units
/// of `clip` at 25 pictures a second from the one `join_at` (a camera that
/// was already running); with `honours_pli` it starts again from the keyframe
/// the moment it is asked, and without, it only reaches its keyframe when the
/// clip comes round again. Returns the offer and what starts it.
async fn camera(
    clip: Vec<Vec<u8>>,
    join_at: usize,
    honours_pli: bool,
    lossy: bool,
) -> (String, impl FnOnce(String) -> tokio::task::JoinHandle<u64>, Arc<AtomicU64>) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let local = socket.local_addr().unwrap();
    let mut rtc = RtcConfig::new().clear_codecs().enable_h264(true).build(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp").unwrap());
    let mut api = rtc.sdp_api();
    let mid = api.add_media(RtcKind::Video, Direction::SendOnly, Some("cam".into()), Some("cam".into()), None);
    let (offer, pending) = api.apply().unwrap();
    let heard = Arc::new(AtomicU64::new(0));
    let counter = heard.clone();
    let start = move |answer: String| {
        rtc.sdp_api().accept_answer(pending, SdpAnswer::from_sdp_string(&answer).unwrap()).unwrap();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 2048];
            let (mut next, mut index, mut time, mut asked) = (Instant::now(), join_at, 3_000_000u64, 0u64);
            let (mut random, mut held): (u64, Option<(Vec<u8>, std::net::SocketAddr)>) = (0x9e37_79b9_7f4a_7c15, None);
            loop {
                let timeout = loop {
                    match rtc.poll_output() {
                        Ok(Output::Timeout(t)) => break t,
                        Ok(Output::Transmit(t)) => {
                            // The network of the loss proof: 5 % lost, 3 % late
                            // by one datagram, 1 % delivered twice.
                            random ^= random << 13;
                            random ^= random >> 7;
                            random ^= random << 17;
                            let roll = if lossy { random % 100 } else { 99 };
                            if roll < 5 {
                                continue;
                            }
                            if roll < 8 {
                                if let Some((late, to)) = held.replace((t.contents.to_vec(), t.destination)) {
                                    let _ = socket.send_to(&late, to).await;
                                }
                                continue;
                            }
                            let _ = socket.send_to(&t.contents, t.destination).await;
                            if roll == 8 {
                                let _ = socket.send_to(&t.contents, t.destination).await;
                            }
                            if let Some((late, to)) = held.take() {
                                let _ = socket.send_to(&late, to).await;
                            }
                        }
                        Ok(Output::Event(str0m::Event::KeyframeRequest(_))) => {
                            asked += 1;
                            counter.fetch_add(1, Ordering::SeqCst);
                            if honours_pli {
                                index = 0;
                            }
                        }
                        Ok(Output::Event(str0m::Event::Closed)) => return asked,
                        Ok(Output::Event(_)) => {}
                        Err(_) => return asked,
                    }
                };
                if Instant::now() >= next {
                    let pt = rtc.writer(mid).and_then(|w| w.payload_params().next().map(|p| p.pt()));
                    if let (Some(pt), Some(writer)) = (pt, rtc.writer(mid)) {
                        let at = MediaTime::new(time, Frequency::NINETY_KHZ);
                        if writer.write(pt, Instant::now(), at, clip[index % clip.len()].clone()).is_ok() {
                            time += 90_000 / FPS;
                            index += 1;
                            next += Duration::from_millis(1000 / FPS);
                        }
                    }
                }
                let wake = tokio::time::Instant::from_std(timeout.min(next));
                tokio::select! {
                    received = socket.recv_from(&mut buf) => {
                        let Ok((n, source)) = received else { continue };
                        let Ok(contents) = buf[..n].try_into() else { continue };
                        let input = Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: local, contents });
                        if rtc.handle_input(input).is_err() {
                            return asked;
                        }
                    }
                    () = tokio::time::sleep_until(wake) => {
                        if rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
                            return asked;
                        }
                    }
                }
            }
        })
    };
    (offer.to_sdp_string(), start, heard)
}

/// FFmpeg decodes `annex_b` with `-xerror`: any error line fails it.
async fn decodes_clean(annex_b: &[u8]) {
    let mut child = Command::new(ffmpeg_path())
        .args(["-hide_banner", "-loglevel", "error", "-xerror", "-f", "h264", "-i", "-", "-f", "null", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let data = annex_b.to_vec();
    let feed = tokio::spawn(async move { stdin.write_all(&data).await });
    let output = child.wait_with_output().await.unwrap();
    let _ = feed.await;
    assert!(output.status.success() && output.stderr.is_empty(), "ffmpeg: {}", String::from_utf8_lossy(&output.stderr));
}

/// Pulls the camera and returns the time from the connection to the first
/// picture, the pictures (Annex B) and the keyframe requests the camera heard.
async fn pull(clip: Vec<Vec<u8>>, join_at: usize, honours_pli: bool, pictures: usize) -> (Duration, Vec<u8>, u64) {
    let (offer, start, _) = camera(clip, join_at, honours_pli, false).await;
    let pulled = pulled("media").await;
    let session =
        WebRtcClient::default().open(loopback_config(), pulled.sink.clone(), CancellationToken::new()).unwrap();
    let answer = session.accept_offer(&offer).await.unwrap();
    let camera = start(answer);
    tokio::time::timeout(WAIT, session.connected()).await.expect("connects").unwrap();
    let connected = Instant::now();
    let mut subscription = tokio::time::timeout(WAIT, pulled.subscription).await.expect("subscribes").unwrap();
    let mut first = None;
    let (mut annex_b, mut count) = (Vec::new(), 0);
    let deadline = Instant::now() + Duration::from_secs(30);
    while count < pictures && Instant::now() < deadline {
        let Ok(Ok(event)) = tokio::time::timeout(Duration::from_secs(15), subscription.recv()).await else { break };
        if let Event::Frame { frame, .. } = event {
            if first.is_none() {
                assert!(frame.keyframe, "the first picture is a keyframe");
                first = Some(connected.elapsed());
            }
            annex_b.extend_from_slice(&frame.to_annex_b());
            count += 1;
        }
    }
    assert_eq!(count, pictures, "pictures that came");
    let stats = session.stats();
    camera.abort();
    eprintln!("first picture after {:?}; {stats:?}", first.unwrap());
    (first.unwrap(), annex_b, stats.pli_sent + stats.fir_sent)
}

#[tokio::test]
async fn a_pull_asks_for_its_first_keyframe() {
    // A 12 s clip with one keyframe: the camera was 4 s in when the pull
    // joined, so the next keyframe, left alone, is 8 s away.
    let Some(clip) = clip(12).await else { return };
    let (first, annex_b, requests) = pull(clip.clone(), 100, true, 50).await;
    assert!(first < Duration::from_secs(2), "the first picture came after {first:?}, not within the second of the ask");
    assert!(requests >= 1, "a request was sent");
    decodes_clean(&annex_b).await;
    assert!(is_idr(&clip[0]) && !is_idr(&clip[100]));
}

#[tokio::test]
async fn a_camera_that_ignores_requests_is_still_asked_again_and_the_pull_waits_for_its_keyframe() {
    // The control: with no answer to the ask the first picture is the clip
    // coming round again (3 s of a 4 s clip left), and the engine kept asking
    // in the meantime, at the pace of one a second at first.
    let Some(clip) = clip(4).await else { return };
    let (first, annex_b, requests) = pull(clip, 25, false, 25).await;
    assert!(first > Duration::from_secs(2), "{first:?}: nothing could start earlier");
    assert!((2..=5).contains(&requests), "{requests} requests in {first:?}");
    decodes_clean(&annex_b).await;
}

#[tokio::test]
async fn a_consumers_request_for_a_keyframe_reaches_the_camera_once_however_many_ask() {
    let Some(clip) = clip(12).await else { return };
    let (offer, start, heard) = camera(clip, 100, true, false).await;
    let pulled = pulled("consumer").await;
    let session =
        WebRtcClient::default().open(loopback_config(), pulled.sink.clone(), CancellationToken::new()).unwrap();
    let answer = session.accept_offer(&offer).await.unwrap();
    let camera = start(answer);
    tokio::time::timeout(WAIT, session.connected()).await.expect("connects").unwrap();
    let mut subscription = tokio::time::timeout(WAIT, pulled.subscription).await.expect("subscribes").unwrap();
    let mut pictures = 0;
    while pictures < 20 {
        if let Ok(Ok(Event::Frame { .. })) = tokio::time::timeout(WAIT, subscription.recv()).await {
            pictures += 1;
        }
    }
    let before = heard.load(Ordering::SeqCst);
    assert_eq!(before, 1, "one request at connect and the picture started: no more");
    // A hundred consumers of a broken picture are one request to the camera
    // within the half second the line allows.
    for _ in 0..100 {
        assert_eq!(pulled.stream.request_keyframe(), 1, "one source took it");
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let after = heard.load(Ordering::SeqCst);
    assert!((1..=3).contains(&(after - before)), "{} requests reached the camera", after - before);
    camera.abort();
}

#[tokio::test]
async fn a_lossy_network_is_repaired_and_every_picture_that_comes_out_decodes() {
    let Some(clip) = clip(12).await else { return };
    // The camera starts at its keyframe (the clip's first unit) and runs 8 s
    // over a network that loses 5 %, delays 3 % and doubles 1 % of its
    // datagrams.
    let (offer, start, heard) = camera(clip, 0, true, true).await;
    let pulled = pulled("lossy").await;
    let session =
        WebRtcClient::default().open(loopback_config(), pulled.sink.clone(), CancellationToken::new()).unwrap();
    let answer = session.accept_offer(&offer).await.unwrap();
    let camera = start(answer);
    tokio::time::timeout(WAIT, session.connected()).await.expect("connects").unwrap();
    let mut subscription = tokio::time::timeout(WAIT, pulled.subscription).await.expect("subscribes").unwrap();
    let (mut annex_b, mut pictures) = (Vec::new(), 0);
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if let Ok(Ok(Event::Frame { frame, .. })) =
            tokio::time::timeout(Duration::from_millis(500), subscription.recv()).await
        {
            annex_b.extend_from_slice(&frame.to_annex_b());
            pictures += 1;
        }
    }
    let stats = session.stats();
    camera.abort();
    eprintln!("lossy: {pictures} pictures; {stats:?}; the camera heard {} requests", heard.load(Ordering::SeqCst));
    assert!(pictures > 100, "{pictures} pictures in 8 s at 25 a second");
    assert!(stats.nack_sent > 0, "the losses were asked for again: {stats:?}");
    decodes_clean(&annex_b).await;
}
