//! Publishing by a stream's name (F13P2, D182): `ANNOUNCE rtsp://host/<stream>`
//! from any peer the ingest lets in, with a raw client.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use common::{Answer, Client, Factory, config, hub, start};
use md5::{Digest, Md5};
use oxrtc_core::{
    ConsumerTag, Credential, Event, Hub, Ingest, IngestConfig, PublishPolicy, StaticAuthorizer, Subscription, Want,
};
use oxrtc_rtsp_server::{ReadAuth, RtspServerConfig};
use tokio::io::AsyncWriteExt;

const SDP: &str = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=test\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
m=audio 0 RTP/AVP 8\r\na=rtpmap:8 PCMA/8000\r\na=control:streamid=0\r\n";
const SDP_TYPE: &str = "Content-Type: application/sdp";
const PUBLISHER: (&str, &str) = ("camera", "pub-pass");
const READER: (&str, &str) = ("viewer", "read-pass");

fn ingest_with(hub: &Arc<Hub>, policy: PublishPolicy, settings: IngestConfig, free: bool) -> Arc<Ingest> {
    let authorizer =
        StaticAuthorizer::new().with_publish(Credential::new(PUBLISHER.0, PUBLISHER.1)).loopback_free(free);
    Ingest::builder(hub.clone()).config(settings.with_policy("rtsp", policy)).authorizer(Arc::new(authorizer)).build()
}

fn serving(ingest: Arc<Ingest>) -> RtspServerConfig {
    RtspServerConfig { ingest: Some(ingest), ..config() }
}

fn new_hub() -> Arc<Hub> {
    hub(Arc::new(Factory::default()))
}

fn md5(text: &str) -> String {
    Md5::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn basic(user: &str, password: &str) -> String {
    format!("Authorization: Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}")))
}

fn digest_line(user: &str, password: &str, challenge: &Answer, method: &str, uri: &str) -> String {
    let header = challenge
        .head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, v)| k.eq_ignore_ascii_case("WWW-Authenticate") && v.trim().starts_with("Digest"))
        .map(|(_, v)| v.trim().to_owned())
        .unwrap();
    let nonce = header.split("nonce=\"").nth(1).unwrap().split('"').next().unwrap();
    let a1 = md5(&format!("{user}:oxrtc:{password}"));
    let a2 = md5(&format!("{method}:{uri}"));
    let (nc, cnonce) = ("00000001", "0a4f113b");
    let response = md5(&format!("{a1}:{nonce}:{nc}:{cnonce}:auth:{a2}"));
    format!(
        "Authorization: Digest username=\"{user}\", realm=\"oxrtc\", nonce=\"{nonce}\", uri=\"{uri}\", \
         algorithm=MD5, qop=auth, nc={nc}, cnonce=\"{cnonce}\", response=\"{response}\""
    )
}

/// ANNOUNCE with the publisher's credential, answering the challenge as FFmpeg does (a peer
/// let in free is not challenged).
async fn announce(c: &mut Client, url: &str, user: &str, password: &str) -> Answer {
    let challenge = c.request("ANNOUNCE", url, &[SDP_TYPE], SDP).await.unwrap();
    if challenge.status != 401 {
        return challenge;
    }
    let line = digest_line(user, password, &challenge, "ANNOUNCE", url);
    c.request("ANNOUNCE", url, &[SDP_TYPE, line.as_str()], SDP).await.unwrap()
}

/// SETUP and RECORD after an accepted ANNOUNCE.
async fn record(c: &mut Client, url: &str) -> Answer {
    let s = c
        .request(
            "SETUP",
            &format!("{url}/streamid=0"),
            &["Transport: RTP/AVP/TCP;unicast;interleaved=0-1;mode=record"],
            "",
        )
        .await
        .unwrap();
    assert_eq!(s.status, 200, "{s:?}");
    let session = format!("Session: {}", s.header("Session").unwrap().split(';').next().unwrap());
    c.request("RECORD", url, &[session.as_str()], "").await.unwrap()
}

async fn publishing(server: &common::Running, name: &str) -> Client {
    let url = server.url(name);
    let mut c = Client::connect(server.addr).await;
    assert_eq!(announce(&mut c, &url, PUBLISHER.0, PUBLISHER.1).await.status, 200);
    assert_eq!(record(&mut c, &url).await.status, 200);
    c
}

fn rtp(seq: u16, ts: u32) -> Vec<u8> {
    let mut p = vec![b'$', 0, 0, 12 + 160, 0x80, 8];
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ts.to_be_bytes());
    p.extend_from_slice(&[0, 0, 0, 1]);
    p.extend_from_slice(&[0xd5; 160]);
    p
}

/// A reader of `name`, once its publisher has published its tracks.
async fn reader(hub: &Hub, name: &str) -> Subscription {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(stream) = hub.get(name)
            && let Ok(sub) = stream.subscribe(&Want::all(), ConsumerTag::new("test")).await
        {
            return sub;
        }
        assert!(Instant::now() < deadline, "no reader of {name}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn frames(sub: &mut Subscription, count: usize) {
    let mut seen = 0;
    while seen < count {
        match tokio::time::timeout(Duration::from_secs(5), sub.recv()).await.expect("no frame").expect("ended") {
            Event::Frame { .. } => seen += 1,
            Event::Tracks(_) | Event::Discontinuity => {}
        }
    }
}

#[tokio::test]
async fn a_closed_policy_is_a_403_that_challenges_nothing() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let server =
        start(hub.clone(), serving(ingest_with(&hub, PublishPolicy::Off, IngestConfig::default(), true))).await;
    let mut c = Client::connect(server.addr).await;
    let a = c.request("ANNOUNCE", &server.url("cam"), &[SDP_TYPE], SDP).await.unwrap();
    assert_eq!(a.status, 403, "{a:?}");
    assert!(a.header("WWW-Authenticate").is_none(), "a closed server does not say what would open it");
    assert!(c.closed_within(Duration::from_secs(2)).await);
}

#[tokio::test]
async fn a_publisher_is_challenged_gives_its_credential_once_and_publishes() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let ingest = ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), false);
    let server = start(hub.clone(), serving(ingest.clone())).await;
    let url = server.url("cam");
    let mut c = Client::connect(server.addr).await;
    let challenge = c.request("ANNOUNCE", &url, &[SDP_TYPE], SDP).await.unwrap();
    assert_eq!(challenge.status, 401);
    let lines: Vec<_> = challenge.head.lines().filter(|l| l.starts_with("WWW-Authenticate")).collect();
    assert_eq!(lines.len(), 2, "Digest and Basic: {lines:?}");
    let line = digest_line(PUBLISHER.0, PUBLISHER.1, &challenge, "ANNOUNCE", &url);
    assert_eq!(c.request("ANNOUNCE", &url, &[SDP_TYPE, line.as_str()], SDP).await.unwrap().status, 200);
    // SETUP and RECORD ride on the connection the ANNOUNCE authenticated.
    assert_eq!(record(&mut c, &url).await.status, 200);
    let mut sub = reader(&hub, "cam").await;
    for i in 0..10u16 {
        c.stream.write_all(&rtp(i, u32::from(i) * 160)).await.unwrap();
    }
    frames(&mut sub, 10).await;
    let listed = ingest.publishers();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].0.as_str(), listed[0].1.protocol, listed[0].1.user.as_deref()),
        ("cam", "rtsp", Some("camera"))
    );
}

#[tokio::test]
async fn basic_publishes_too_and_a_wrong_credential_is_refused_after_a_pause_and_closed() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let server =
        start(hub.clone(), serving(ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), false))).await;
    let url = server.url("cam");
    let mut c = Client::connect(server.addr).await;
    let line = basic(PUBLISHER.0, PUBLISHER.1);
    assert_eq!(c.request("ANNOUNCE", &url, &[SDP_TYPE, line.as_str()], SDP).await.unwrap().status, 200);

    let mut bad = Client::connect(server.addr).await;
    let line = basic(PUBLISHER.0, "nope");
    let started = Instant::now();
    let a = bad.request("ANNOUNCE", &url, &[SDP_TYPE, line.as_str()], SDP).await.unwrap();
    assert_eq!(a.status, 401, "{a:?}");
    assert!(started.elapsed() >= Duration::from_millis(240), "a guess costs 250 ms: {:?}", started.elapsed());
    assert!(bad.closed_within(Duration::from_secs(2)).await);

    let mut bad = Client::connect(server.addr).await;
    let challenge = bad.request("ANNOUNCE", &url, &[SDP_TYPE], SDP).await.unwrap();
    let line = digest_line(PUBLISHER.0, "nope", &challenge, "ANNOUNCE", &url);
    assert_eq!(bad.request("ANNOUNCE", &url, &[SDP_TYPE, line.as_str()], SDP).await.unwrap().status, 401);
    assert!(bad.closed_within(Duration::from_secs(2)).await);
}

#[tokio::test]
async fn a_publisher_is_never_asked_for_a_readers_credential_and_a_reader_cannot_publish() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let config = RtspServerConfig {
        auth: Some(ReadAuth::new(READER.0, READER.1)),
        ..serving(ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), false))
    };
    let server = start(hub.clone(), config).await;
    let url = server.url("cam");

    // What FFmpeg does: OPTIONS first, answered with the credential of its URL.
    let mut c = Client::connect(server.addr).await;
    let challenge = c.request("OPTIONS", &url, &[], "").await.unwrap();
    assert_eq!(challenge.status, 401);
    let line = digest_line(PUBLISHER.0, PUBLISHER.1, &challenge, "OPTIONS", &url);
    assert_eq!(c.request("OPTIONS", &url, &[line.as_str()], "").await.unwrap().status, 200);
    let line = digest_line(PUBLISHER.0, PUBLISHER.1, &challenge, "ANNOUNCE", &url);
    assert_eq!(c.request("ANNOUNCE", &url, &[SDP_TYPE, line.as_str()], SDP).await.unwrap().status, 200);
    assert_eq!(record(&mut c, &url).await.status, 200);

    // The publisher's credential reads nothing.
    let mut c = Client::connect(server.addr).await;
    let challenge = c.request("DESCRIBE", &url, &[], "").await.unwrap();
    let line = digest_line(PUBLISHER.0, PUBLISHER.1, &challenge, "DESCRIBE", &url);
    assert_eq!(c.request("DESCRIBE", &url, &[line.as_str()], "").await.unwrap().status, 401);
    // The reader's credential publishes nothing.
    let mut c = Client::connect(server.addr).await;
    let challenge = c.request("ANNOUNCE", &url, &[SDP_TYPE], SDP).await.unwrap();
    let line = digest_line(READER.0, READER.1, &challenge, "ANNOUNCE", &url);
    assert_eq!(c.request("ANNOUNCE", &url, &[SDP_TYPE, line.as_str()], SDP).await.unwrap().status, 401);
    assert!(c.closed_within(Duration::from_secs(2)).await);
}

#[tokio::test]
async fn after_an_announce_a_connection_may_not_read_without_the_readers_credential() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let config = RtspServerConfig {
        auth: Some(ReadAuth::new(READER.0, READER.1)),
        ..serving(ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), true))
    };
    let server = start(hub.clone(), config).await;
    let url = server.url("cam");
    let mut c = Client::connect(server.addr).await;
    // Loopback is free for publishing here, not for reading.
    assert_eq!(c.request("ANNOUNCE", &url, &[SDP_TYPE], SDP).await.unwrap().status, 200);
    assert_eq!(c.request("DESCRIBE", &url, &[], "").await.unwrap().status, 401);
}

#[tokio::test]
async fn names_and_policies_decide_which_streams_a_client_reaches() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let streams = ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), true);
    let server = start(hub.clone(), serving(streams)).await;
    for (path, status) in [("nothere", 404), ("a/b", 400), ("_publish/abcdef", 404), (".hidden", 400), ("..%2fx", 400)]
    {
        let mut c = Client::connect(server.addr).await;
        let a = c.request("ANNOUNCE", &server.url(path), &[SDP_TYPE], SDP).await.unwrap();
        assert_eq!(a.status, status, "{path}: {a:?}");
    }
    assert!(hub.get("nothere").is_none(), "a refused name makes nothing");

    // Under `any` the stream is made for the client and goes with it.
    let hub = new_hub();
    let any = ingest_with(&hub, PublishPolicy::Any, IngestConfig::default(), true);
    let server = start(hub.clone(), serving(any)).await;
    let c = publishing(&server, "fresh").await;
    assert!(hub.get("fresh").is_some());
    drop(c);
    let deadline = Instant::now() + Duration::from_secs(5);
    while hub.get("fresh").is_some() {
        assert!(Instant::now() < deadline, "the stream outlived its publisher");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn the_newcomer_replaces_the_publisher_and_its_readers_go_on() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let server =
        start(hub.clone(), serving(ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), true))).await;
    let mut first = publishing(&server, "cam").await;
    let mut sub = reader(&hub, "cam").await;
    for i in 0..5u16 {
        first.stream.write_all(&rtp(i, u32::from(i) * 160)).await.unwrap();
    }
    frames(&mut sub, 5).await;

    let mut second = publishing(&server, "cam").await;
    assert!(first.closed_within(Duration::from_secs(3)).await, "the replaced publisher's connection ends");
    for i in 0..20u16 {
        second.stream.write_all(&rtp(i, 100_000 + u32::from(i) * 160)).await.unwrap();
    }
    frames(&mut sub, 5).await;
}

#[tokio::test]
async fn with_override_off_the_newcomer_is_refused_at_record_and_the_first_goes_on() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let settings = IngestConfig { override_publisher: false, ..IngestConfig::default() };
    let server = start(hub.clone(), serving(ingest_with(&hub, PublishPolicy::Streams, settings, true))).await;
    let mut first = publishing(&server, "cam").await;
    let url = server.url("cam");
    let mut second = Client::connect(server.addr).await;
    assert_eq!(second.request("ANNOUNCE", &url, &[SDP_TYPE], SDP).await.unwrap().status, 200);
    assert_eq!(record(&mut second, &url).await.status, 400);
    let mut sub = reader(&hub, "cam").await;
    first.stream.write_all(&rtp(0, 0)).await.unwrap();
    first.stream.write_all(&rtp(1, 160)).await.unwrap();
    frames(&mut sub, 2).await;
}

#[tokio::test]
async fn an_announce_that_never_records_costs_the_publisher_nothing_and_ends() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let config = RtspServerConfig {
        setup_play_timeout: Duration::from_millis(500),
        ..serving(ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), true))
    };
    let server = start(hub.clone(), config).await;
    let mut first = publishing(&server, "cam").await;
    let url = server.url("cam");
    let mut idle = Client::connect(server.addr).await;
    assert_eq!(idle.request("ANNOUNCE", &url, &[SDP_TYPE], SDP).await.unwrap().status, 200);
    assert!(idle.closed_within(Duration::from_secs(3)).await, "no RECORD in time");
    // The publisher before it never noticed.
    first.stream.write_all(&rtp(0, 0)).await.unwrap();
    let mut sub = reader(&hub, "cam").await;
    first.stream.write_all(&rtp(1, 160)).await.unwrap();
    frames(&mut sub, 1).await;
}

#[tokio::test]
async fn a_silent_publisher_ends_at_the_timeout_it_asked_for() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let server =
        start(hub.clone(), serving(ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), true))).await;
    let url = server.url("cam?timeout=1");
    let mut c = Client::connect(server.addr).await;
    assert_eq!(c.request("ANNOUNCE", &url, &[SDP_TYPE], SDP).await.unwrap().status, 200);
    assert_eq!(record(&mut c, &url).await.status, 200);
    let started = Instant::now();
    assert!(c.closed_within(Duration::from_secs(10)).await, "a silent publisher is let go");
    assert!(started.elapsed() < Duration::from_secs(5), "the timeout of the URL, not the server's 60 s");
}

#[tokio::test]
async fn what_cannot_be_carried_is_a_415_that_names_it_and_a_mixed_announce_keeps_the_good_tracks() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let server =
        start(hub.clone(), serving(ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), true))).await;
    let url = server.url("cam");
    let head = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=x\r\nt=0 0\r\n";
    let vp9 = "m=video 0 RTP/AVP 96\r\na=rtpmap:96 VP9/90000\r\n";
    // FLAC has no RTP payload format here: nobody carries it (MPEG audio is carried since F30 MPG4).
    let flac = "m=audio 0 RTP/AVP 97\r\na=rtpmap:97 FLAC/48000/2\r\n";
    let mut c = Client::connect(server.addr).await;
    let a = c.request("ANNOUNCE", &url, &[SDP_TYPE], &format!("{head}{vp9}{flac}")).await.unwrap();
    assert_eq!(a.status, 415, "{a:?}");
    assert!(a.body.contains("vp9") && a.body.contains("flac"), "{}", a.body);
    // A client sets up every media it announced: the one nobody carries is answered, its data dropped.
    let vp9 = "m=video 0 RTP/AVP 96\r\na=rtpmap:96 VP9/90000\r\na=control:streamid=1\r\n";
    let pcma = "m=audio 0 RTP/AVP 8\r\na=rtpmap:8 PCMA/8000\r\na=control:streamid=0\r\n";
    let mut c = Client::connect(server.addr).await;
    assert_eq!(c.request("ANNOUNCE", &url, &[SDP_TYPE], &format!("{head}{vp9}{pcma}")).await.unwrap().status, 200);
    let set_up = |track: &str, channels: &str| {
        (format!("{url}/{track}"), format!("Transport: RTP/AVP/TCP;unicast;interleaved={channels};mode=record"))
    };
    let (target, transport) = set_up("streamid=1", "2-3");
    let a = c.request("SETUP", &target, &[transport.as_str()], "").await.unwrap();
    assert_eq!(a.status, 200, "the media nobody carries is set up all the same: {a:?}");
    let (target, transport) = set_up("streamid=0", "0-1");
    assert_eq!(c.request("SETUP", &target, &[transport.as_str()], "").await.unwrap().status, 200);
    let session = format!("Session: {}", a.header("Session").unwrap().split(';').next().unwrap());
    assert_eq!(c.request("RECORD", &url, &[session.as_str()], "").await.unwrap().status, 200);
    // Bytes on the channel of the media nobody carries change nothing; the carried one flows.
    c.stream.write_all(&[b'$', 2, 0, 16, 0x80, 96, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 3, 4]).await.unwrap();
    let mut sub = reader(&hub, "cam").await;
    for i in 0..3u16 {
        c.stream.write_all(&rtp(i, u32::from(i) * 160)).await.unwrap();
    }
    frames(&mut sub, 3).await;
    // Only a media that is skipped and carries nothing set up is a refusal.
    let mut only_skipped = Client::connect(server.addr).await;
    let a = only_skipped.request("ANNOUNCE", &url, &[SDP_TYPE], &format!("{head}{vp9}")).await.unwrap();
    assert_eq!(a.status, 415, "{a:?}");
    // A codec that is carried, described so that nothing can read it (AAC
    // without its `config=`), is named too.
    let aac = "m=audio 0 RTP/AVP 98\r\na=rtpmap:98 MPEG4-GENERIC/48000/2\r\n";
    let mut c = Client::connect(server.addr).await;
    let a = c.request("ANNOUNCE", &url, &[SDP_TYPE], &format!("{head}{aac}")).await.unwrap();
    assert_eq!(a.status, 415, "{a:?}");
    assert!(a.body.contains("audio aac"), "{}", a.body);
    // A body that says nothing of its type is no SDP.
    let mut c = Client::connect(server.addr).await;
    assert_eq!(c.request("ANNOUNCE", &url, &[], SDP).await.unwrap().status, 415);
}

#[tokio::test]
async fn a_second_record_is_answered_and_keeps_what_a_new_reader_starts_from() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let server =
        start(hub.clone(), serving(ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), true))).await;
    let url = server.url("cam");
    let video = "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=x\r\nt=0 0\r\nm=video 0 RTP/AVP 96\r\n\
a=rtpmap:96 H264/90000\r\na=control:streamid=0\r\n\
a=fmtp:96 packetization-mode=1; sprop-parameter-sets=Z2QAHqwsaoLA9puCgIKgAAADACAAAAMD0IAA,aO4xshsA\r\n";
    let mut c = Client::connect(server.addr).await;
    assert_eq!(c.request("ANNOUNCE", &url, &[SDP_TYPE], video).await.unwrap().status, 200);
    assert_eq!(record(&mut c, &url).await.status, 200);
    let mut first = reader(&hub, "cam").await;
    // One keyframe: an IDR slice in one packet, its marker set.
    let mut packet = vec![b'$', 0, 0, 12 + 4, 0x80, 0x80 | 96, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
    packet.extend_from_slice(&[0x65, 0x88, 0x84, 0x00]);
    c.stream.write_all(&packet).await.unwrap();
    frames(&mut first, 1).await;
    let again = c.request("RECORD", &url, &[], "").await.unwrap();
    assert_eq!(again.status, 200, "{again:?}");
    // A reader that joins now starts from that keyframe, which nothing sends again.
    let mut late = reader(&hub, "cam").await;
    frames(&mut late, 1).await;
}

#[tokio::test]
async fn an_operator_who_kicks_the_stream_ends_the_connection() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let ingest = ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), true);
    let server = start(hub.clone(), serving(ingest.clone())).await;
    let mut c = publishing(&server, "cam").await;
    assert!(ingest.kick("cam"));
    assert!(c.closed_within(Duration::from_secs(3)).await);
}

#[tokio::test]
async fn publications_are_bounded_per_address_and_a_refusal_is_a_503() {
    let hub = new_hub();
    hub.upsert("a", &["publisher:"]).unwrap();
    hub.upsert("b", &["publisher:"]).unwrap();
    let settings = IngestConfig { max_per_address: 1, ..IngestConfig::default() };
    let server = start(hub.clone(), serving(ingest_with(&hub, PublishPolicy::Streams, settings, true))).await;
    let _a = publishing(&server, "a").await;
    let url = server.url("b");
    let mut c = Client::connect(server.addr).await;
    assert_eq!(c.request("ANNOUNCE", &url, &[SDP_TYPE], SDP).await.unwrap().status, 200);
    assert_eq!(record(&mut c, &url).await.status, 503);
}

#[tokio::test]
async fn a_token_publication_is_untouched_by_the_registry_beside_it() {
    let hub = new_hub();
    hub.upsert("cam", &["publisher:"]).unwrap();
    let server =
        start(hub.clone(), serving(ingest_with(&hub, PublishPolicy::Streams, IngestConfig::default(), true))).await;
    let mut c = Client::connect(server.addr).await;
    let a = c
        .request("ANNOUNCE", &server.url("_publish/0123456789abcdef0123456789abcdef"), &[SDP_TYPE], SDP)
        .await
        .unwrap();
    assert_eq!(a.status, 404, "an unknown token is the token registry's 404, not the ingest's");
}
