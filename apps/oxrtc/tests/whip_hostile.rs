//! Hostile publishers against the binary (WHIPQ3): a flood of offers, bodies
//! that trickle or swell, sessions that never connect, a publisher far over
//! its rate, hostile pictures, a takeover storm and guessed session ids. Each
//! test names the bound it hits; `THREAT_MODEL.md` names the test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
#[path = "../../../crates/webrtc/tests/common/publisher.rs"]
#[allow(dead_code, clippy::all, clippy::pedantic)]
mod publisher;
mod whip_kit;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use base64::Engine;
use publisher::{Unit, offerer};
use str0m::media::MediaKind;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use common::launch::{API_PASS, API_USER};
use common::whep::play_as;
use whip_kit::{STREAM, Server, camera_config, gop, keep_sending};

/// An offer a camera would make; nothing answers its ICE, so the session it
/// opens never connects.
async fn an_offer() -> String {
    offerer(camera_config(), &[MediaKind::Video]).await.sdp
}

fn basic() -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("{API_USER}:{API_PASS}"))
}

/// `total` offers to `/<stream>/whip` over one keep-alive connection: how many
/// got each status, and how many `503` had no `Retry-After`.
async fn flood(api: SocketAddr, stream: &str, offer: &str, total: usize) -> (BTreeMap<u16, usize>, usize) {
    let request = format!(
        "POST /{stream}/whip HTTP/1.1\r\nHost: {api}\r\nAuthorization: Basic {}\r\nContent-Type: application/sdp\r\n\
         Content-Length: {}\r\n\r\n{offer}",
        basic(),
        offer.len()
    );
    let mut statuses = BTreeMap::new();
    let mut unmarked = 0;
    let mut socket = TcpStream::connect(api).await.unwrap();
    let mut pending = Vec::new();
    for _ in 0..total {
        socket.write_all(request.as_bytes()).await.unwrap();
        let (status, head) = one_reply(&mut socket, &mut pending).await;
        *statuses.entry(status).or_insert(0) += 1;
        if status == 503 && !head.to_ascii_lowercase().contains("\r\nretry-after: 1") {
            unmarked += 1;
        }
        if head.to_ascii_lowercase().contains("\r\nconnection: close") {
            socket = TcpStream::connect(api).await.unwrap();
            pending.clear();
        }
    }
    (statuses, unmarked)
}

/// The next reply's status and head off a kept connection.
async fn one_reply(socket: &mut TcpStream, pending: &mut Vec<u8>) -> (u16, String) {
    let mut buf = [0u8; 4096];
    loop {
        if let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&pending[..end]).into_owned();
            let length: usize = head
                .lines()
                .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(str::to_owned))
                .map_or(0, |v| v.trim().parse().unwrap());
            if pending.len() >= end + 4 + length {
                let status = head.split(' ').nth(1).unwrap().parse().unwrap();
                pending.drain(..end + 4 + length);
                return (status, head);
            }
        }
        let n = tokio::time::timeout(Duration::from_secs(20), socket.read(&mut buf)).await.unwrap().unwrap();
        assert!(n > 0, "the server closed a kept connection without an answer");
        pending.extend_from_slice(&buf[..n]);
    }
}

fn memory_of(pid: u32) -> u64 {
    let pid = sysinfo::Pid::from_u32(pid);
    let mut system = sysinfo::System::new();
    system.refresh_process(pid);
    system.process(pid).map_or(0, sysinfo::Process::memory)
}

/// How long a new viewer takes to get 100 pictures of a 25 fps publisher.
async fn hundred_pictures(api: SocketAddr) -> Duration {
    let started = Instant::now();
    let auth = (API_USER, API_PASS);
    let played = play_as(api, auth, STREAM, None, false, 100, Duration::from_secs(20)).await;
    assert!(played.video_frames >= 100, "the viewer got {} pictures", played.video_frames);
    started.elapsed()
}

#[tokio::test]
async fn a_flood_of_offers_holds_no_more_publishers_than_the_address_may_and_viewers_keep_their_pictures() {
    let limits = "  max_publishers_per_ip: 4\n  handshake_timeout_ms: 120000\n";
    let server = Server::start_with("", limits, 4).await;
    let camera = server.publish().await.unwrap_or_else(|reply| panic!("{}", reply.text()));
    let feed = keep_sending(camera.peer.clone());
    let offer = an_offer().await;
    // Three more places, held by sessions that never connect: four of four.
    for n in 0..3 {
        let reply = server.post_to(&format!("p{n}"), &offer).await;
        assert_eq!(reply.status, 201, "p{n}: {}", reply.text());
    }
    let quiet = hundred_pictures(server.api).await;

    let pid = server.oxrtc.child.id().unwrap();
    let before = memory_of(pid);
    let during = tokio::spawn(hundred_pictures(server.api));
    let flooding = Instant::now();
    let (statuses, unmarked) = flood(server.api, "p3", &offer, 10_000).await;
    let flooding = flooding.elapsed();
    let during = during.await.unwrap();
    let grown = memory_of(pid).saturating_sub(before);

    assert_eq!(statuses, BTreeMap::from([(503, 10_000)]));
    assert_eq!(unmarked, 0, "a 503 without Retry-After: 1");
    assert!(grown < 20 * 1024 * 1024, "the flood grew the server by {grown} bytes");
    assert!(during < quiet + Duration::from_secs(1), "100 pictures took {during:?} during the flood, {quiet:?} before");
    eprintln!("flood: 10000 offers in {flooding:?}, quiet {quiet:?}, during {during:?}, memory +{grown}");
    feed.abort();
    server.stop().await;
}

/// The camera's offer with `lines` added after its first media line's own.
fn padded(offer: &str, lines: &str) -> String {
    format!("{offer}{lines}")
}

#[tokio::test]
async fn swollen_offers_are_refused_within_the_caps_and_leak_no_place() {
    let server = Server::start_with("", "  handshake_timeout_ms: 2000\n", 0).await;
    let offer = an_offer().await;
    // Over the API's 64 KiB (and the engine's 128 KiB): refused on the size alone.
    for size in [65 * 1024, 129 * 1024, 1024 * 1024] {
        let body =
            padded(&offer, &"a=x:0123456789012345678901234567890123456789012345678901234567\r\n".repeat(size / 62 + 1));
        let reply = server.post_offer(&body).await;
        assert_eq!(reply.status, 413, "{size}: {}", reply.text());
    }
    // Under the size cap, made to be expensive.
    let media: String = "m=video 9 UDP/TLS/RTP/SAVPF 96\r\n".repeat(1500);
    let rids: String = (0..3000).map(|n| format!("a=rid:{n} send\r\n")).collect();
    let candidates: String =
        (0..900).map(|n| format!("a=candidate:{n} 1 udp 1 127.0.0.1 {} typ host\r\n", 1024 + n)).collect();
    let fmtp = format!("a=fmtp:96 {}\r\n", "p=1;".repeat(14_000));
    let groups: String = (0..1200).map(|n| format!("a=ssrc-group:FID {n} {}\r\n", n + 1)).collect();
    for (what, lines) in
        [("m-lines", media), ("rids", rids), ("candidates", candidates), ("fmtp", fmtp), ("ssrc", groups)]
    {
        let started = Instant::now();
        let reply = server.post_offer(&padded(&offer, &lines)).await;
        assert!(matches!(reply.status, 201 | 400 | 406 | 413), "{what}: {} {}", reply.status, reply.text());
        assert!(started.elapsed() < Duration::from_secs(5), "{what} took {:?}", started.elapsed());
        eprintln!("swollen offer {what}: {}", reply.status);
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    // Every place is free again: the default allows eight from one address.
    for n in 0..8 {
        let reply = server.post_offer(&offer).await;
        assert_eq!(reply.status, 201, "offer {n}: {}", reply.text());
    }
    server.stop().await;
}

#[tokio::test]
async fn a_body_that_trickles_is_cut_at_the_deadline_and_takes_no_place() {
    let server = Server::start_with("  request_timeout_seconds: 2\n", "  max_publishers_per_ip: 1\n", 0).await;
    let mut socket = TcpStream::connect(server.api).await.unwrap();
    let head = format!(
        "POST /{STREAM}/whip HTTP/1.1\r\nHost: {}\r\nAuthorization: Basic {}\r\nContent-Type: application/sdp\r\n\
         Content-Length: 4000\r\n\r\n",
        server.api,
        basic()
    );
    socket.write_all(head.as_bytes()).await.unwrap();
    let started = Instant::now();
    let (mut read, mut write) = socket.into_split();
    let drip = tokio::spawn(async move {
        while write.write_all(b"v").await.is_ok() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    let mut reply = Vec::new();
    let ended = tokio::time::timeout(Duration::from_secs(75), read.read_to_end(&mut reply)).await;
    assert!(ended.is_ok(), "the slow request was still open after 75 s");
    let reply = String::from_utf8_lossy(&reply);
    assert!(reply.starts_with("HTTP/1.1 408"), "{reply}");
    assert!(started.elapsed() < Duration::from_secs(10), "cut only after {:?}", started.elapsed());
    eprintln!("slow body: cut after {:?} with {}", started.elapsed(), reply.lines().next().unwrap_or("no answer"));
    drip.abort();
    // The one place this address has is still free.
    let answered = server.post_offer(&an_offer().await).await;
    assert_eq!(answered.status, 201, "{}", answered.text());
    server.stop().await;
}

#[tokio::test]
async fn sessions_that_never_connect_give_their_places_back_at_the_handshake_deadline() {
    let limits = "  max_publishers: 16\n  max_publishers_per_ip: 16\n  handshake_timeout_ms: 10000\n";
    let server = Server::start_with("", limits, 16).await;
    let offer = an_offer().await;
    let names: Vec<String> = (0..16).map(|n| format!("p{n}")).collect();
    for round in 0..2 {
        // All at once: an unoptimised build takes a while to answer each one.
        let filling = Instant::now();
        let posted = futures_util::future::join_all(names.iter().map(|name| server.post_to(name, &offer))).await;
        for (name, reply) in names.iter().zip(posted) {
            assert_eq!(reply.status, 201, "round {round} {name}: {}", reply.text());
        }
        let full = server.post_offer(&offer).await;
        assert_eq!(full.status, 503, "after {:?}: {}", filling.elapsed(), full.text());
        eprintln!("never connect: 16 places filled in {:?}", filling.elapsed());
        tokio::time::sleep(Duration::from_secs(12)).await;
    }
    server.stop().await;
}

/// Big pictures: 40 kB each at 25 a second, 8 Mbit/s.
fn heavy(first: u64) -> Vec<Unit> {
    gop(first)
        .into_iter()
        .map(|mut unit| {
            unit.data.extend(std::iter::repeat_n(0x55, 40_000));
            unit
        })
        .collect()
}

/// Whether the session of `location` is still there: a candidate is added to it.
async fn alive(server: &Server, location: &str) -> bool {
    let fragment = "a=ice-ufrag:x\r\n";
    let body = Some(("application/trickle-ice-sdpfrag", fragment.as_bytes()));
    server.send("PATCH", location, body).await.status != 404
}

#[tokio::test]
async fn a_publisher_far_over_its_rate_is_cut_after_the_grace() {
    let server = Server::start_with("", "  publish_max_mbps: 1\n", 0).await;
    let camera = server.publish().await.unwrap_or_else(|reply| panic!("{}", reply.text()));
    let peer = camera.peer.clone();
    let feed = tokio::spawn(async move {
        let mut first = 0;
        loop {
            peer.try_send(heavy(first)).await;
            first += 25;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    let started = Instant::now();
    while alive(&server, &camera.location).await {
        assert!(started.elapsed() < Duration::from_secs(40), "still publishing 40 s at 8 times the limit");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    eprintln!("over rate: cut after {:?}", started.elapsed());
    assert!(started.elapsed() >= Duration::from_secs(4), "cut before the 5 s grace: {:?}", started.elapsed());
    feed.abort();
    server.stop().await;
}

#[tokio::test]
async fn hostile_pictures_leave_the_session_and_its_readers_standing() {
    let server = Server::start().await;
    let camera = server.publish().await.unwrap_or_else(|reply| panic!("{}", reply.text()));
    camera.peer.send(gop(0)).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let unit = |data: Vec<u8>, time: u64, at: u64| Unit {
        line: 0,
        codec: str0m::format::Codec::H264,
        data,
        time,
        at: Duration::from_millis(at),
    };
    // A 4 MiB picture, a 2 MiB parameter set, and time that jumps to the end, to zero and back.
    let mut picture = vec![0, 0, 0, 1, 0x41, 0x88];
    picture.resize(4 * 1024 * 1024, 0x33);
    let mut parameters = vec![0, 0, 0, 1, 0x67];
    parameters.resize(2 * 1024 * 1024, 0x42);
    let small = vec![0, 0, 0, 1, 0x41, 0x88, 1, 2, 3];
    camera
        .peer
        .send(vec![
            unit(picture, 100_000, 0),
            unit(parameters, 103_600, 300),
            unit(small.clone(), u64::MAX / 2, 600),
            unit(small.clone(), 0, 640),
            unit(small.clone(), u64::from(u32::MAX) - 10, 680),
            unit(vec![0xff; 40], 107_200, 720),
            unit(Vec::new(), 110_800, 760),
        ])
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(alive(&server, &camera.location).await, "the session ended");
    let peer = camera.peer.clone();
    let feed = tokio::spawn(async move {
        let mut first = 200;
        loop {
            peer.try_send(gop(first)).await;
            first += 25;
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    let auth = (API_USER, API_PASS);
    let played = play_as(server.api, auth, STREAM, None, false, 25, Duration::from_secs(15)).await;
    feed.abort();
    // The session's closing line says what was taken and what was refused.
    let _ = server.send("DELETE", &camera.location, None).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ended: Vec<String> = server.oxrtc.log().into_iter().filter(|line| line.contains("session ended")).collect();
    assert!(played.video_frames >= 25, "the viewer got {} pictures; {ended:?}", played.video_frames);
    server.stop().await;
}

/// The publishers the stream's listing shows now.
fn producers(entry: &serde_json::Value) -> usize {
    entry["producers"].as_array().map_or(0, Vec::len)
}

#[tokio::test]
async fn a_takeover_storm_leaves_one_publication_and_no_place_behind() {
    let server = Server::start_with("", "  handshake_timeout_ms: 3000\n", 0).await;
    let first = server.publish().await.unwrap_or_else(|reply| panic!("{}", reply.text()));
    let feed = keep_sending(first.peer.clone());
    let auth = (API_USER, API_PASS);
    let watching = tokio::spawn({
        let api = server.api;
        async move { play_as(api, auth, STREAM, None, false, 100_000, Duration::from_secs(20)).await }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    let offer = an_offer().await;
    // Four clients that take the stream over from each other for 10 s, as fast
    // as they are answered, with the listing read meanwhile.
    let end = Instant::now() + Duration::from_secs(10);
    let storm = futures_util::future::join_all((0..4).map(|_| async {
        let mut statuses = Vec::new();
        while Instant::now() < end {
            statuses.push(server.post_offer(&offer).await.status);
        }
        statuses
    }));
    let listings = async {
        let mut most = 0;
        while Instant::now() < end {
            most = most.max(producers(&server.listing().await));
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        most
    };
    let (answered, most) = tokio::join!(storm, listings);
    let mut statuses = BTreeMap::new();
    for status in answered.into_iter().flatten() {
        *statuses.entry(status).or_insert(0usize) += 1;
    }
    let taken = statuses.get(&201).copied().unwrap_or(0);
    feed.abort();
    assert_eq!(statuses.len(), 1, "a replaced publisher kept its place: {statuses:?}");
    assert!(taken >= 20, "{taken} takeovers in 10 s");
    assert!(most <= 1, "{most} publications listed at once");
    let last = server.publish().await.unwrap_or_else(|reply| panic!("{}", reply.text()));
    let feed = keep_sending(last.peer.clone());
    let played = play_as(server.api, auth, STREAM, None, false, 25, Duration::from_secs(15)).await;
    assert!(played.video_frames >= 25, "after the storm the viewer got {} pictures", played.video_frames);
    let watched = watching.await.unwrap();
    assert!(watched.connected && watched.video_frames > 0, "the reader of before the storm got nothing");
    eprintln!(
        "takeover storm: {taken} takeovers, most listed {most}, the early viewer got {} pictures",
        watched.video_frames
    );
    feed.abort();
    server.stop().await;
}

#[tokio::test]
async fn guessed_session_ids_get_401_or_404_and_no_id_reaches_the_log() {
    let server = Server::start().await;
    let camera = server.publish().await.unwrap_or_else(|reply| panic!("{}", reply.text()));
    let id = camera.location.rsplit('/').next().unwrap().to_owned();
    let guess: String = id.chars().rev().collect();
    let fragment: &[u8] = b"a=ice-ufrag:x\r\n";
    // A text that cannot be an id is `400 invalid secret`, MediaMTX's word for it.
    let malformed = server.send("DELETE", &format!("/{STREAM}/whip/..%2F"), None).await;
    assert_eq!(malformed.status, 400, "{}", malformed.text());
    for target in [format!("/{STREAM}/whip/{guess}"), format!("/api/webrtc/{guess}")] {
        let gone = server.send("DELETE", &target, None).await;
        assert_eq!(gone.status, 404, "DELETE {target}: {}", gone.text());
        let body = Some(("application/trickle-ice-sdpfrag", fragment));
        let patched = server.send("PATCH", &target, body).await;
        assert_eq!(patched.status, 404, "PATCH {target}: {}", patched.text());
    }
    // Without the credential, the right id and a guess say the same.
    for target in [camera.location.clone(), format!("/{STREAM}/whip/{guess}")] {
        for method in ["DELETE", "PATCH"] {
            let reply = common::Request::new(method, &target).send(server.api).await;
            assert_eq!(reply.status, 401, "{method} {target} with no credential: {}", reply.text());
        }
    }
    let posted = common::Request::new("POST", &format!("/{STREAM}/whip")).send(server.api).await;
    assert_eq!(posted.status, 401, "{}", posted.text());
    assert!(alive(&server, &camera.location).await);
    for line in server.oxrtc.log() {
        assert!(!line.contains(&id) && !line.contains(&guess), "a session id in the log: {line}");
    }
    server.stop().await;
}
