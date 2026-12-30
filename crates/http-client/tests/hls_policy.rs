//! The address policy of the HLS client (D238) on the real path: stand-in
//! origins on 127.0.0.1 and on a non-loopback address of this machine, a
//! playlist that sends a request inward, and a table of host spellings.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{Reply, Req, Server, lan_address, ok, status};
use oxrtc_core::{SourceError, SourceSpec};
use oxrtc_http_client::{
    Client, ClientOptions, HttpClientConfig, HttpFactory, Kind, OwnEndpoints, Policy, Request, Resolver,
};
use oxrtc_net::{Class, classify};
use url::Url;

const MORE_PRIVATE: &str = "target in a more private network than the playlist";

fn client_with(source: &str, policy: Policy) -> Client {
    let factory = HttpFactory::new(HttpClientConfig { policy, ..HttpClientConfig::default() });
    let spec = SourceSpec::parse(source).unwrap();
    let options = ClientOptions { header_timeout: Duration::from_secs(5), ..ClientOptions::default() };
    factory.client(&spec, options, None).unwrap()
}

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

fn pointing_at(target: String) -> impl Fn(&Req) -> Reply + Send + Sync + 'static {
    move |req: &Req| match req.path.as_str() {
        "/away" => Reply::Raw(status(302, &[&format!("Location: {target}")])),
        _ => Reply::Raw(ok("text/plain", b"here")),
    }
}

async fn refusal(client: &Client, target: &Url, request: &Request) -> String {
    match client.get(target, request).await {
        Err(SourceError::Declined(text)) => text,
        Err(other) => panic!("{target}: {other:?}, not a refusal"),
        Ok(_) => panic!("{target} was reached"),
    }
}

fn lan() -> Option<IpAddr> {
    let found = lan_address();
    if found.is_none() {
        eprintln!("no non-loopback address on this machine: the test has nothing to listen on");
    }
    found
}

#[tokio::test]
async fn a_lan_origin_cannot_send_the_client_to_loopback_or_to_the_metadata_address() {
    let Some(lan) = lan() else { return };
    let inside = Server::start(|_| Reply::Raw(ok("text/plain", b"the API"))).await;
    for target in [inside.url("/secret"), "http://169.254.169.254/latest/meta-data/".to_owned()] {
        let origin = Server::start_on(lan, pointing_at(target.clone())).await;
        let client = client_with(&origin.url("/"), Policy::default());
        let why = refusal(&client, &url(&origin.url("/away")), &Request::new(Kind::Playlist)).await;
        let class = if target.contains("169.254") { "link-local" } else { "loopback" };
        assert_eq!(why, format!("{MORE_PRIVATE} ({class})"), "{target}");
        assert_eq!(client.stats().refused.load(Ordering::Relaxed), 1);
    }
    assert!(inside.requests().is_empty(), "the loopback server was asked");
}

#[tokio::test]
async fn a_loopback_origin_reaches_its_lan_and_a_lan_origin_its_own_kind() {
    let Some(lan) = lan() else { return };
    let neighbour = Server::start_on(lan, |_| Reply::Raw(ok("text/plain", b"neighbour"))).await;
    let home = Server::start(pointing_at(neighbour.url("/x"))).await;
    let client = client_with(&home.url("/"), Policy::default());
    let reply = client.get(&url(&home.url("/away")), &Request::new(Kind::Playlist)).await.unwrap();
    assert_eq!(reply.bytes().await.unwrap().as_ref(), b"neighbour");
    // A LAN origin redirecting to another LAN address is the same class.
    let second = Server::start_on(lan, |_| Reply::Raw(ok("text/plain", b"second"))).await;
    let first = Server::start_on(lan, pointing_at(second.url("/y"))).await;
    let client = client_with(&first.url("/"), Policy::default());
    if classify(lan) <= Class::Private {
        let reply = client.get(&url(&first.url("/away")), &Request::new(Kind::Playlist)).await.unwrap();
        assert_eq!(reply.bytes().await.unwrap().as_ref(), b"second");
    }
}

#[tokio::test]
async fn a_reply_says_the_class_of_the_address_it_came_from() {
    let home = Server::start(|_| Reply::Raw(ok("text/plain", b"x"))).await;
    let client = client_with(&home.url("/"), Policy::default());
    let reply = client.get(&url(&home.url("/")), &Request::new(Kind::Playlist)).await.unwrap();
    assert_eq!(reply.peer_class(), Some(Class::Loopback));
    reply.bytes().await.unwrap();
    let Some(lan) = lan() else { return };
    let origin = Server::start_on(lan, |_| Reply::Raw(ok("text/plain", b"x"))).await;
    let client = client_with(&origin.url("/"), Policy::default());
    let reply = client.get(&url(&origin.url("/")), &Request::new(Kind::Playlist)).await.unwrap();
    assert_eq!(reply.peer_class(), Some(classify(lan)));
}

#[tokio::test]
async fn a_url_named_by_a_public_playlist_may_not_be_loopback_even_on_the_sources_own_origin() {
    let home = Server::start(|_| Reply::Raw(ok("text/plain", b"x"))).await;
    let client = client_with(&home.url("/"), Policy::default());
    // The source's own URL is the operator's choice.
    client.get(&url(&home.url("/")), &Request::new(Kind::Playlist)).await.unwrap().bytes().await.unwrap();
    // The same origin named by a playlist that came from a public address is not.
    let mut named = Request::new(Kind::Segment);
    named.reference = Some(Class::Public);
    let why = refusal(&client, &url(&home.url("/seg.ts")), &named).await;
    assert_eq!(why, format!("{MORE_PRIVATE} (loopback)"));
    // Nor is it reached on the connection kept from the first request.
    assert_eq!(home.requests().len(), 1, "a request went out");
    // A playlist that came from loopback may name it.
    named.reference = Some(Class::Loopback);
    client.get(&url(&home.url("/seg.ts")), &named).await.unwrap().bytes().await.unwrap();
}

#[tokio::test]
async fn allowing_private_targets_lifts_the_ceiling_by_the_source_or_by_the_process() {
    let Some(lan) = lan() else { return };
    let inside = Server::start(|_| Reply::Raw(ok("text/plain", b"inside"))).await;
    let origin = Server::start_on(lan, pointing_at(inside.url("/x"))).await;
    let by_stream = client_with(&format!("{}#allow_private", origin.url("/")), Policy::default());
    let by_process = client_with(&origin.url("/"), Policy { allow_private: true, ..Policy::default() });
    for client in [by_stream, by_process] {
        let reply = client.get(&url(&origin.url("/away")), &Request::new(Kind::Playlist)).await.unwrap();
        assert_eq!(reply.bytes().await.unwrap().as_ref(), b"inside");
    }
}

#[tokio::test]
async fn this_servers_own_listeners_stay_refused_when_private_targets_are_allowed() {
    let Some(lan) = lan() else { return };
    let own = Server::start(|_| Reply::Raw(ok("text/plain", b"the API"))).await;
    let policy = Policy { allow_private: true, own: OwnEndpoints { ports: vec![own.port], ..OwnEndpoints::default() } };
    let origin = Server::start_on(lan, pointing_at(own.url("/api/streams"))).await;
    let client = client_with(&origin.url("/"), policy.clone());
    let why = refusal(&client, &url(&origin.url("/away")), &Request::new(Kind::Playlist)).await;
    assert_eq!(why, "target is one of this server's own listeners");
    assert!(own.requests().is_empty());
    // A loopback origin is itself on this machine: its playlist may name it.
    let loopback = Server::start(pointing_at(own.url("/x"))).await;
    let client = client_with(&loopback.url("/"), policy);
    client.get(&url(&loopback.url("/away")), &Request::new(Kind::Playlist)).await.unwrap().bytes().await.unwrap();
}

#[tokio::test]
async fn the_sources_own_url_may_be_this_servers_own_listener() {
    let own = Server::start(|_| Reply::Raw(ok("text/plain", b"mine"))).await;
    let policy = Policy { own: OwnEndpoints { ports: vec![own.port], ..OwnEndpoints::default() }, ..Policy::default() };
    let client = client_with(&own.url("/"), policy);
    let reply = client.get(&url(&own.url("/")), &Request::new(Kind::Playlist)).await.unwrap();
    assert_eq!(reply.bytes().await.unwrap().as_ref(), b"mine");
}

/// Every way to write the loopback, private, link-local and metadata
/// addresses that a URL parser or a resolver reads as one: none is reached by
/// a request that a public playlist named.
#[tokio::test]
async fn sixty_spellings_of_an_inside_address_are_refused_before_a_connection() {
    let spellings = [
        "127.0.0.1",
        "127.1",
        "127.0.1",
        "127.000.000.001",
        "127.255.255.254",
        "2130706433",
        "0x7f000001",
        "0x7f.0.0.1",
        "0x7f.1",
        "017700000001",
        "0177.0.0.1",
        "0177.1",
        "0300.0250.0.1",
        "[::1]",
        "[0:0:0:0:0:0:0:1]",
        "[::]",
        "0.0.0.0",
        "0",
        "0x0",
        "[::ffff:127.0.0.1]",
        "[::ffff:7f00:1]",
        "[::127.0.0.1]",
        "[64:ff9b::7f00:1]",
        "[2002:7f00:1::]",
        "localhost",
        "LOCALHOST",
        "LocalHost",
        "localhost.",
        "foo.localhost",
        "a.b.localhost.",
        "ｌｏｃａｌｈｏｓｔ",
        "10.0.0.1",
        "10.255.255.255",
        "172.16.0.1",
        "172.31.255.254",
        "192.168.0.1",
        "192.168.255.1",
        "100.64.0.1",
        "100.100.100.200",
        "169.254.169.254",
        "169.254.0.1",
        "169.254.169.253",
        "2852039166",
        "0xa9fea9fe",
        "0251.0376.0251.0376",
        "169.254.43518",
        "169.16689662",
        "[fe80::1]",
        "[fd00:ec2::254]",
        "[::ffff:169.254.169.254]",
        "[::ffff:a9fe:a9fe]",
        "[64:ff9b::a9fe:a9fe]",
        "[2002:a9fe:a9fe::]",
        "[fc00::1]",
        "[fd12:3456:789a::1]",
        "[fec0::1]",
        "168.63.129.16",
        "198.18.0.1",
        "192.0.0.192",
        "224.0.0.1",
        "255.255.255.255",
    ];
    assert!(spellings.len() >= 60, "{}", spellings.len());
    let home = Server::start(|_| Reply::Raw(ok("text/plain", b"x"))).await;
    let client = client_with(&home.url("/"), Policy::default());
    let mut request = Request::new(Kind::Segment);
    request.reference = Some(Class::Public);
    for spelling in spellings {
        let target = url(&format!("http://{spelling}:9/segment.ts"));
        let why = refusal(&client, &target, &request).await;
        assert!(why.starts_with(MORE_PRIVATE), "{spelling}: {why}");
    }
    assert_eq!(client.stats().refused.load(Ordering::Relaxed), spellings.len() as u64);
    assert_eq!(client.stats().connects.load(Ordering::Relaxed), 0, "a connection was made");
}

#[tokio::test]
async fn a_connection_kept_for_one_playlist_is_not_lent_to_a_more_public_one() {
    let home = Server::start(|_| Reply::Raw(ok("text/plain", b"x"))).await;
    let client = client_with(&home.url("/"), Policy::default());
    client.get(&url(&home.url("/a")), &Request::new(Kind::Playlist)).await.unwrap().bytes().await.unwrap();
    let mut public = Request::new(Kind::Playlist);
    public.reference = Some(Class::Public);
    refusal(&client, &url(&home.url("/b")), &public).await;
    assert_eq!(home.requests().len(), 1);
    // The kept connection is still there for the playlist that may use it.
    client.get(&url(&home.url("/c")), &Request::new(Kind::Playlist)).await.unwrap().bytes().await.unwrap();
    assert_eq!(client.stats().connects.load(Ordering::Relaxed), 1);
}

/// A listener on `0.0.0.0` or `[::]` answers on every address of the host:
/// its port is refused on this machine's LAN address too, and not on another
/// host's.
#[tokio::test]
async fn a_listener_on_every_address_is_refused_on_the_lan_address_of_this_machine() {
    let Some(lan) = lan() else { return };
    let own = Server::start_on(lan, |_| Reply::Raw(ok("text/plain", b"the API"))).await;
    let ports = vec![own.port];
    let policy = Policy {
        allow_private: true,
        own: OwnEndpoints { ports: ports.clone(), wildcard: ports, ..OwnEndpoints::default() },
    };
    let origin = Server::start_on(lan, |_| Reply::Raw(ok("text/plain", b"playlist"))).await;
    let client = client_with(&origin.url("/"), policy);
    let request = Request { reference: Some(Class::Private), ..Request::new(Kind::Segment) };
    let why = refusal(&client, &url(&own.url("/api/streams")), &request).await;
    assert_eq!(why, "target is one of this server's own listeners");
    assert!(own.requests().is_empty());
    assert!(oxrtc_net::is_this_host(lan) && !oxrtc_net::is_this_host("198.51.100.7".parse().unwrap()));
}

/// A name that changes its answer between two connections (DNS rebinding): it
/// is asked once for each connection, the connection goes to the address that
/// was looked at, and the answer that turned inward is refused.
#[tokio::test]
async fn a_name_that_turns_inward_is_refused_and_the_address_looked_at_is_the_one_connected_to() {
    let Some(lan) = lan() else { return };
    let inside = Server::start(|_| Reply::Raw(ok("text/plain", b"the API"))).await;
    let outside = Server::start_on(lan, |_| Reply::Raw(status(200, &["Connection: close", "Content-Length: 0"]))).await;
    let asked = Arc::new(AtomicUsize::new(0));
    let (count, first, then) = (asked.clone(), SocketAddr::new(lan, outside.port), inside.port);
    let resolver: Resolver = Arc::new(move |_: &str, _| {
        if count.fetch_add(1, Ordering::SeqCst) == 0 {
            vec![first]
        } else {
            vec![SocketAddr::from(([127, 0, 0, 1], then))]
        }
    });
    let factory = HttpFactory::new(HttpClientConfig::default());
    let options = ClientOptions { resolver: Some(resolver), ..ClientOptions::default() };
    let client = factory.client(&SourceSpec::parse("http://camera.test/").unwrap(), options, None).unwrap();
    let request = Request { reference: Some(Class::Private), ..Request::new(Kind::Segment) };
    let target = url("http://camera.test/segment.ts");

    client.get(&target, &request).await.unwrap().bytes().await.unwrap();
    assert_eq!((asked.load(Ordering::SeqCst), outside.requests().len()), (1, 1));
    assert_eq!(refusal(&client, &target, &request).await, format!("{MORE_PRIVATE} (loopback)"));
    assert_eq!(asked.load(Ordering::SeqCst), 2, "one lookup for each connection");
    assert!(inside.requests().is_empty(), "the loopback server was asked");
}
