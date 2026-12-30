//! The life of a publisher's session (WHIP): an ICE restart by `PATCH`, a camera that only TCP or
//! a relay reaches, takeovers, the server's stop, and a data channel nobody answers.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::paths::candidates_of;
use common::publisher::{PublisherClient, Unit, connect_publisher_through};
use common::turn_server::TurnServer;
use common::whipkit::{camera, camera_units, ingest_of, publish, whip_server};
use common::*;
use oxrtc_core::{CancellationToken, ConsumerTag, Event, MediaKind, PublishRequest, Subscription, Want};
use oxrtc_webrtc::{IceServer, MAX_ICE_RESTARTS, PublishConfig, ResourceError, WebRtcConfig, WebRtcServer};
use str0m::media::{Direction, MediaKind as RtcKind};
use str0m::{Candidate, Rtc};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};

const PWD: &str = "abcdefghijklmnopqrstuvwx";

/// The camera's clip `runs` later than the first one sent, so that its clock goes on.
async fn units_after(runs: u64) -> Vec<Unit> {
    let mut units = camera_units(2).await;
    for unit in &mut units {
        let rate = if unit.line == 0 { 90_000 } else { 48_000 };
        unit.time += runs * 20 * rate;
    }
    units
}

/// A reader of the stream `name`, once it has media.
async fn reader(hub: &Arc<oxrtc_core::Hub>, name: &str) -> Subscription {
    let stream = hub.get(name).expect("the publisher's stream");
    tokio::time::timeout(WAIT, stream.subscribe(&Want::all(), ConsumerTag::new("test"))).await.unwrap().unwrap()
}

/// Reads until `count` pictures came.
async fn pictures(sub: &mut Subscription, count: usize) {
    let mut kinds: Vec<MediaKind> = Vec::new();
    let mut seen = 0;
    while seen < count {
        match tokio::time::timeout(WAIT, sub.recv()).await.expect("pictures within the wait").unwrap() {
            Event::Tracks(list) => kinds = list.iter().map(|t| t.kind).collect(),
            // A reader that joined with the list known sees frames first: the picture is track 0.
            Event::Frame { track, .. } if kinds.get(track).copied().unwrap_or(MediaKind::Video) == MediaKind::Video => {
                seen += 1;
            }
            _ => {}
        }
    }
}

fn line<'a>(sdp: &'a str, prefix: &str) -> &'a str {
    sdp.lines().find_map(|l| l.strip_prefix(prefix)).unwrap_or_else(|| panic!("{prefix} in {sdp}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_publisher_whose_network_changed_restarts_ice_and_its_readers_go_on() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    client.send(units_after(0).await).await;
    assert!(eventually(WAIT, || client.seen.connected.load(Ordering::SeqCst)).await);
    let mut sub = reader(&hub, "cam").await;
    pictures(&mut sub, 10).await;

    // Another address, other credentials: what a browser's `restartIce()` sends.
    let fragment = client.restart().await;
    let restarted = server.trickle(&client.answered.resource, &fragment).await.unwrap().expect("a restart");
    assert_ne!(restarted.ufrag, line(&client.answered.sdp, "a=ice-ufrag:"), "new credentials of the server");
    assert_eq!(line(&restarted.fragment, "a=ice-ufrag:"), restarted.ufrag);
    assert!(restarted.fragment.contains("a=candidate:"), "{}", restarted.fragment);
    assert!(restarted.fragment.contains("a=ice-options:trickle ice2"), "{}", restarted.fragment);
    client.restarted(&restarted.fragment).await;

    // Pictures sent after the restart reach the reader that was there before it.
    tokio::time::sleep(Duration::from_millis(500)).await;
    while tokio::time::timeout(Duration::from_millis(200), sub.recv()).await.is_ok() {}
    client.send(units_after(1).await).await;
    pictures(&mut sub, 10).await;
    assert_eq!(server.publisher_count(), 1);
    // The same credentials again are a plain trickle.
    assert_eq!(server.trickle(&client.answered.resource, &fragment).await, Ok(None));
    server.close(&client.answered.resource).await.unwrap();
    assert_eq!(server.publisher_count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_needs_usable_credentials_and_is_bounded_for_one_session() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    let id = client.answered.resource.clone();
    for bad in ["a=ice-ufrag:other\r\n", "a=ice-ufrag:other\r\na=ice-pwd:short\r\n", "a=ice-ufrag:x\r\n"] {
        let refused = server.trickle(&id, bad).await;
        assert!(matches!(refused, Err(ResourceError::BadFragment(_))), "{bad:?}: {refused:?}");
    }
    for n in 0..MAX_ICE_RESTARTS {
        let restarted = server.trickle(&id, &format!("a=ice-ufrag:peer{n}\r\na=ice-pwd:{PWD}\r\n")).await;
        assert!(matches!(restarted, Ok(Some(_))), "restart {n}: {restarted:?}");
    }
    let over = server.trickle(&id, &format!("a=ice-ufrag:last\r\na=ice-pwd:{PWD}\r\n")).await;
    assert!(matches!(over, Err(ResourceError::BadFragment(_))), "{over:?}");
    assert_eq!(server.publisher_count(), 1, "a refused restart costs nothing else");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_viewer_restarts_its_ice_too() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    client.send(units_after(0).await).await;
    assert!(eventually(WAIT, || client.seen.connected.load(Ordering::SeqCst)).await);
    let mut rtc = browser(false).build(Instant::now());
    let mut api = rtc.sdp_api();
    api.add_media(RtcKind::Video, Direction::RecvOnly, None, None, None);
    let offer = api.apply().unwrap().0.to_sdp_string();
    let stream = hub.get("cam").unwrap();
    let viewer = server.answer_resource(stream, &offer, None, None).await.unwrap();
    let fragment = format!("a=ice-ufrag:moved\r\na=ice-pwd:{PWD}\r\n");
    let restarted = server.trickle(&viewer.resource, &fragment).await.unwrap().expect("a restart");
    assert_ne!(restarted.ufrag, line(&viewer.sdp, "a=ice-ufrag:"));
    assert!(restarted.fragment.contains("a=candidate:"), "{}", restarted.fragment);
    server.close(&viewer.resource).await.unwrap();
}

/// A bridge from a camera's UDP to the server's ICE-TCP candidate (RFC 4571 framing): the server
/// sees a TCP peer and nothing else.
async fn tcp_bridge(udp: UdpSocket, server: std::net::SocketAddr) {
    let (mut reader, mut writer) = TcpStream::connect(server).await.unwrap().into_split();
    let udp = Arc::new(udp);
    let (camera, mut seen) = tokio::sync::watch::channel(None);
    let back = udp.clone();
    tokio::spawn(async move {
        let mut length = [0u8; 2];
        while reader.read_exact(&mut length).await.is_ok() {
            let mut frame = vec![0u8; usize::from(u16::from_be_bytes(length))];
            if reader.read_exact(&mut frame).await.is_err() {
                return;
            }
            let to = *seen.wait_for(Option::is_some).await.unwrap();
            if let Some(to) = to {
                let _ = back.send_to(&frame, to).await;
            }
        }
    });
    let mut buf = vec![0u8; 2048];
    loop {
        let Ok((n, from)) = udp.recv_from(&mut buf).await else { continue };
        let _ = camera.send(Some(from));
        let mut framed = u16::try_from(n).unwrap().to_be_bytes().to_vec();
        framed.extend_from_slice(&buf[..n]);
        if writer.write_all(&framed).await.is_err() {
            return;
        }
    }
}

/// `answer` with `candidates` in place of its own.
fn with_candidates(answer: &str, candidates: &[String]) -> String {
    let mut out = String::new();
    let mut given = false;
    for text in answer.lines() {
        if text.starts_with("a=candidate:") {
            if !std::mem::replace(&mut given, true) {
                for candidate in candidates {
                    out += &format!("a={}\r\n", candidate.trim_start_matches("a="));
                }
            }
            continue;
        }
        out += text;
        out += "\r\n";
    }
    out
}

async fn flows(hub: &Arc<oxrtc_core::Hub>, client: &PublisherClient) {
    client.send(units_after(0).await).await;
    assert!(eventually(WAIT, || client.seen.connected.load(Ordering::SeqCst)).await);
    let mut sub = reader(hub, "cam").await;
    pictures(&mut sub, 5).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_publisher_that_only_tcp_reaches_is_published() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let config = WebRtcConfig { listen: "127.0.0.1:0".parse().unwrap(), tcp: true, ..WebRtcConfig::default() };
    let server = WebRtcServer::bind(config, CancellationToken::new()).await.unwrap();
    let bridge = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let at = bridge.local_addr().unwrap();
    let mut target = None;
    let client =
        connect_publisher_through(&server, &ingest, "cam", camera(), &[RtcKind::Video, RtcKind::Audio], |answer| {
            target = candidates_of(answer, "host", "tcp").first().copied();
            with_candidates(answer, &[Candidate::host(at, "udp").unwrap().to_sdp_string()])
        })
        .await
        .unwrap();
    tokio::spawn(tcp_bridge(bridge, target.expect("an ICE-TCP passive candidate in the answer")));
    flows(&hub, &client).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_publisher_that_only_a_relay_reaches_is_published() {
    let turn = TurnServer::start("user", "password").await;
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let relay = IceServer {
        urls: vec![format!("turn:{}?transport=udp", turn.addr)],
        username: Some("user".into()),
        credential: Some("password".into()),
    };
    let config =
        WebRtcConfig { listen: "127.0.0.1:0".parse().unwrap(), ice_servers: vec![relay], ..WebRtcConfig::default() };
    let server = WebRtcServer::bind(config, CancellationToken::new()).await.unwrap();
    let client =
        connect_publisher_through(&server, &ingest, "cam", camera(), &[RtcKind::Video, RtcKind::Audio], |answer| {
            let relayed = candidates_of(answer, "relay", "udp");
            assert!(!relayed.is_empty(), "the answer offers a relayed candidate: {answer}");
            let lines: Vec<String> = answer
                .lines()
                .filter(|l| l.starts_with("a=candidate:") && l.contains(" typ relay"))
                .map(str::to_owned)
                .collect();
            with_candidates(answer, &lines)
        })
        .await
        .unwrap();
    flows(&hub, &client).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_takeover_ends_the_old_session_at_once_and_the_reader_stays() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let first = publish(&server, &ingest, "cam").await.unwrap();
    first.send(units_after(0).await).await;
    assert!(eventually(WAIT, || first.seen.connected.load(Ordering::SeqCst)).await);
    let mut sub = reader(&hub, "cam").await;
    pictures(&mut sub, 5).await;

    let second = publish(&server, &ingest, "cam").await.unwrap();
    let answered = Instant::now();
    while server.publisher_count() != 1 {
        assert!(answered.elapsed() < Duration::from_secs(2), "the old session did not end");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    println!("the old session ended {} ms after the new answer", answered.elapsed().as_millis());
    assert!(server.close(&first.answered.resource).await.is_err(), "the old resource is gone");
    while tokio::time::timeout(Duration::from_millis(100), sub.recv()).await.is_ok() {}
    second.send(units_after(1).await).await;
    pictures(&mut sub, 5).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_hundred_takeovers_leak_no_session_task_or_place() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let metrics = tokio::runtime::Handle::current().metrics();
    let (_rtc, offer) = data_offer(false);
    let peer = "127.0.0.1:9".parse().unwrap();
    let request = PublishRequest { protocol: "whip", path: "cam", peer, credentials: None };
    server.accept_publisher(&ingest, &request, &offer, None).await.unwrap();
    let tasks = metrics.num_alive_tasks();
    let mut last = String::new();
    for n in 0..200 {
        last = server.accept_publisher(&ingest, &request, &offer, None).await.unwrap().resource;
        assert!(eventually(WAIT, || server.publisher_count() == 1).await, "takeover {n}");
    }
    assert!(eventually(WAIT, || metrics.num_alive_tasks() <= tasks).await, "{} > {tasks}", metrics.num_alive_tasks());
    assert_eq!(server.session_count(), 1);
    assert_eq!(server.publishers().len(), 1);
    server.close(&last).await.unwrap();
    assert_eq!((server.session_count(), server.publisher_count(), ingest.publishers().len()), (0, 0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_stop_of_the_server_ends_every_publication() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let client = publish(&server, &ingest, "cam").await.unwrap();
    client.send(units_after(0).await).await;
    assert!(eventually(WAIT, || client.seen.connected.load(Ordering::SeqCst)).await);
    server.shutdown();
    assert!(eventually(WAIT, || server.publisher_count() == 0 && hub.get("cam").is_none()).await);
    assert!(ingest.publishers().is_empty());
}

/// A camera's offer with a picture and, when `channel` is set, a data channel.
fn data_offer(channel: bool) -> ((Rtc, str0m::change::SdpPendingOffer), String) {
    let mut rtc = camera().build(Instant::now());
    rtc.add_local_candidate(Candidate::host("127.0.0.1:9".parse().unwrap(), "udp").unwrap());
    let mut api = rtc.sdp_api();
    api.add_media(RtcKind::Video, Direction::SendOnly, None, None, None);
    if channel {
        api.add_channel("chat".into());
    }
    let (offer, pending) = api.apply().unwrap();
    let sdp = offer.to_sdp_string();
    ((rtc, pending), sdp)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_data_channel_a_publisher_offers_is_refused_in_the_answer_and_not_failed() {
    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let ((mut rtc, pending), offer) = data_offer(true);
    assert!(offer.contains("m=application "), "{offer}");
    let peer = "127.0.0.1:9".parse().unwrap();
    let request = PublishRequest { protocol: "whip", path: "cam", peer, credentials: None };
    let answered = server.accept_publisher(&ingest, &request, &offer, None).await.unwrap();
    assert_eq!(line(&answered.sdp, "m=application ").split(' ').next(), Some("0"), "{}", answered.sdp);
    let answer = str0m::change::SdpAnswer::from_sdp_string(&answered.sdp).unwrap();
    rtc.sdp_api().accept_answer(pending, answer).expect("the client takes the answer");
}

/// One request on a connection of its own: the status, the headers, the body.
async fn http(port: u16, method: &str, path: &str, kind: &str, body: &str) -> (u16, String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: {kind}\r\nIf-Match: *\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    tokio::time::timeout(WAIT, stream.read_to_string(&mut answer)).await.expect("a reply").unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head.to_ascii_lowercase(), body.to_owned())
}

/// The names of the attribute and media lines of a fragment, in order, each once.
fn grammar(fragment: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for text in fragment.lines().filter(|l| !l.is_empty()) {
        let name = text.split([':', ' ']).next().unwrap_or(text).to_owned();
        if name != "a=ice-lite" && !names.contains(&name) {
            names.push(name);
        }
    }
    names.sort_unstable();
    names
}

/// The same offer and the same restart on MediaMTX 1.21.3 and here: `200`, the media type, an
/// `ETag` of the new user name fragment, and a fragment of the same lines.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_is_answered_as_mediamtx_answers_it() {
    let Some(binary) = common::refs::binary_mtx() else { return skip("MediaMTX not found") };
    let (_mtx, _, port) = common::refs::mediamtx(binary).await;
    let ((_rtc, _), offer) = data_offer(false);
    let (status, head, _) = http(port, "POST", "/cam/whip", "application/sdp", &offer).await;
    assert_eq!(status, 201, "{head}");
    let location = head.lines().find_map(|l| l.strip_prefix("location: ")).expect("a session").to_owned();
    let fragment = format!(
        "a=ice-ufrag:moved\r\na=ice-pwd:{PWD}\r\nm=video 9 UDP/TLS/RTP/SAVPF 0\r\na=mid:0\r\n\
         a=candidate:1 1 udp 2130706431 127.0.0.1 9 typ host\r\n"
    );
    let (status, head, theirs) = http(port, "PATCH", &location, "application/trickle-ice-sdpfrag", &fragment).await;
    assert_eq!(status, 200, "{head}{theirs}");
    assert!(head.contains("content-type: application/trickle-ice-sdpfrag"), "{head}");
    let ufrag = line(&theirs, "a=ice-ufrag:").to_ascii_lowercase();
    assert!(head.contains(&format!("etag: \"{ufrag}\"")), "{head}");

    let hub = hub(FakeFactory::default());
    let ingest = ingest_of(&hub, true);
    let server = whip_server(PublishConfig::default(), 4).await;
    let request =
        PublishRequest { protocol: "whip", path: "cam", peer: "127.0.0.1:9".parse().unwrap(), credentials: None };
    let answered = server.accept_publisher(&ingest, &request, &offer, None).await.unwrap();
    let ours = server.trickle(&answered.resource, &fragment).await.unwrap().expect("a restart");
    println!("MediaMTX:\n{theirs}\noxrtc:\n{}", ours.fragment);
    assert_eq!(grammar(&ours.fragment), grammar(&theirs), "MediaMTX:\n{theirs}\noxrtc:\n{}", ours.fragment);
}
