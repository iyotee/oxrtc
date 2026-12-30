//! The listener of SRV3 on real sockets: every bound it holds a peer to, and
//! FFmpeg 8.0.1 against it.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::media::clip;
use common::peers::tools::ffmpeg;
use common::{Amf, TIMEOUT, Wire, command, holds};
use oxrtc_core::CancellationToken;
use oxrtc_rtmp::message::{COMMAND_AMF0, Control, UserControl};
use oxrtc_rtmp::server::{DEFAULT_MAX_CONNECTIONS, SETUP_MAX_MESSAGE};
use oxrtc_rtmp::{ClientHandshake, ConnState, Counter, Message, RtmpServer, RtmpServerConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A listener on a port of its own, stopped when dropped.
struct Listener {
    addr: SocketAddr,
    registry: oxrtc_rtmp::ConnRegistry,
    stats: oxrtc_rtmp::RtmpStats,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn start(change: impl FnOnce(&mut RtmpServerConfig)) -> Listener {
    let mut config = RtmpServerConfig { listen: "127.0.0.1:0".parse().unwrap(), ..RtmpServerConfig::default() };
    change(&mut config);
    let server = RtmpServer::bind(config).await.unwrap();
    let (addr, registry, stats) = (server.local_addr(), server.registry(), server.stats());
    let cancel = CancellationToken::new();
    let task = tokio::spawn(server.run(cancel.clone()));
    Listener { addr, registry, stats, cancel, task }
}

async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + TIMEOUT;
    while !done() {
        assert!(Instant::now() < end, "{what}: still not");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Reads until the server closes; the time it took.
async fn closed(socket: &mut TcpStream) -> Duration {
    let start = Instant::now();
    let mut buffer = [0u8; 8192];
    loop {
        match tokio::time::timeout(TIMEOUT, socket.read(&mut buffer)).await.expect("never closed") {
            Ok(0) | Err(_) => return start.elapsed(),
            Ok(_) => {}
        }
    }
}

async fn shaken(addr: SocketAddr) -> Wire {
    let socket = TcpStream::connect(addr).await.unwrap();
    let (wire, ..) = Wire::connect(socket, |out| ClientHandshake::plain(0, out).unwrap()).await;
    wire
}

/// The next command or status the server sends.
async fn said(wire: &mut Wire) -> Option<Message> {
    loop {
        let message = wire.next().await?;
        if message.type_id == COMMAND_AMF0 {
            return Some(message);
        }
    }
}

async fn connect(wire: &mut Wire, tc_url: &str) {
    let object = [("app", Amf::Text("live")), ("tcUrl", Amf::Text(tc_url)), ("flashVer", Amf::Text("FMLE/3.0"))];
    wire.command(0, &[Amf::Text("connect"), Amf::Number(1.0), Amf::Object(&object)]).await;
    let answer = said(wire).await.expect("no answer to connect");
    assert!(holds(&answer.payload, "NetConnection.Connect.Success"));
}

async fn connected(addr: SocketAddr) -> Wire {
    let mut wire = shaken(addr).await;
    connect(&mut wire, "rtmp://127.0.0.1/live").await;
    wire
}

/// Reads the commands until one holds `text`, then the close.
async fn told_and_closed(wire: &mut Wire, text: &str) {
    loop {
        let message = said(wire).await.unwrap_or_else(|| panic!("closed before {text}"));
        if holds(&message.payload, text) {
            break;
        }
    }
    while wire.next().await.is_some() {}
}

#[tokio::test]
async fn a_connection_is_in_the_registry_while_it_lasts() {
    let listener = start(|_| {}).await;
    let mut wire = shaken(listener.addr).await;
    connect(&mut wire, "rtmp://127.0.0.1/live?user=me&pass=hunter2&video=h264").await;
    let list = listener.registry.list();
    assert_eq!(list.len(), 1);
    let seen = &list[0];
    assert_eq!((seen.state, seen.user_agent.as_str()), (ConnState::Idle, "FMLE/3.0"));
    assert_eq!(seen.query, "user=***&pass=***&video=h264");
    assert!(seen.inbound_bytes > 3000 && seen.outbound_bytes > 3000, "{seen:?}");
    drop(wire);
    eventually("the entry goes", || listener.registry.is_empty()).await;
    eventually("counted", || listener.stats.get(Counter::PeerClosed) == 1).await;
    assert_eq!(listener.stats.get(Counter::Accepted), 1);
    assert_eq!(listener.stats.get(Counter::Connected), 1);
    assert!(listener.stats.get(Counter::InboundBytes) > 3000);
}

#[tokio::test(flavor = "multi_thread")]
async fn connection_257_is_turned_away_when_256_are_in_use() {
    let listener = start(|config| config.max_connections_per_ip = 1000).await;
    let mut held = Vec::new();
    for _ in 0..DEFAULT_MAX_CONNECTIONS {
        held.push(shaken(listener.addr).await);
    }
    assert_eq!(listener.registry.len(), 256);
    let mut extra = TcpStream::connect(listener.addr).await.unwrap();
    closed(&mut extra).await;
    assert_eq!(listener.stats.get(Counter::RefusedFull), 1);
    // A place that is given back is taken.
    held.pop();
    eventually("a place comes back", || listener.registry.len() == 255).await;
    held.push(shaken(listener.addr).await);
}

#[tokio::test]
async fn an_address_holds_its_share_and_no_more() {
    let listener = start(|config| config.max_connections_per_ip = 2).await;
    let _held = [shaken(listener.addr).await, shaken(listener.addr).await];
    for _ in 0..20 {
        let mut extra = TcpStream::connect(listener.addr).await.unwrap();
        closed(&mut extra).await;
    }
    assert_eq!(listener.stats.get(Counter::RefusedPerAddress), 20);
    assert_eq!(listener.registry.len(), 2);
}

#[tokio::test]
async fn a_full_listener_lets_a_silent_connection_go_for_one_that_speaks() {
    let listener = start(|config| config.max_connections = 2).await;
    let mut first = TcpStream::connect(listener.addr).await.unwrap();
    let _second = TcpStream::connect(listener.addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let _served = connected(listener.addr).await;
    closed(&mut first).await;
    assert_eq!(listener.stats.get(Counter::RefusedFull), 0);
}

#[tokio::test]
async fn a_silent_client_is_closed_when_the_handshake_is_due() {
    let listener = start(|config| config.handshake_timeout = Duration::from_millis(400)).await;
    let mut socket = TcpStream::connect(listener.addr).await.unwrap();
    let took = closed(&mut socket).await;
    assert!((Duration::from_millis(300)..Duration::from_secs(5)).contains(&took), "{took:?}");
    eventually("counted", || listener.stats.get(Counter::HandshakeTimeout) == 1).await;
}

#[tokio::test]
async fn a_byte_at_a_time_does_not_stretch_the_handshake() {
    let listener = start(|config| config.handshake_timeout = Duration::from_millis(500)).await;
    let socket = TcpStream::connect(listener.addr).await.unwrap();
    let (mut read, mut write) = socket.into_split();
    let dribble = tokio::spawn(async move {
        while write.write_all(&[3]).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    let start = Instant::now();
    let mut buffer = [0u8; 4096];
    while matches!(tokio::time::timeout(TIMEOUT, read.read(&mut buffer)).await.expect("never closed"), Ok(n) if n > 0) {
    }
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    eventually("counted", || listener.stats.get(Counter::HandshakeTimeout) == 1).await;
    dribble.abort();
}

#[tokio::test]
async fn what_is_not_a_handshake_is_closed_at_once() {
    let listener = start(|_| {}).await;
    let mut socket = TcpStream::connect(listener.addr).await.unwrap();
    socket.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    assert!(closed(&mut socket).await < Duration::from_secs(5));
    eventually("counted", || listener.stats.get(Counter::HandshakeFailed) == 1).await;
}

#[tokio::test]
async fn a_handshake_and_then_nothing_is_closed_when_publish_or_play_is_due() {
    let listener = start(|config| config.read_timeout = Duration::from_millis(400)).await;
    let mut wire = shaken(listener.addr).await;
    assert!(wire.next().await.is_none());
    eventually("counted", || listener.stats.get(Counter::SetupTimeout) == 1).await;
}

#[tokio::test]
async fn keeping_busy_does_not_stretch_the_time_to_publish() {
    let listener = start(|config| config.read_timeout = Duration::from_millis(600)).await;
    let mut wire = connected(listener.addr).await;
    let ping = Control::UserControl(UserControl::PingRequest(1)).message();
    let start = Instant::now();
    while wire.send(&ping).await && wire.drain() {
        assert!(start.elapsed() < Duration::from_secs(10), "pings kept the connection");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    eventually("counted", || listener.stats.get(Counter::SetupTimeout) == 1).await;
}

/// The header of a command message that says it holds `length` bytes, with the
/// first 128 of them.
fn declared(length: u32) -> Vec<u8> {
    let mut bytes = vec![0x05, 0, 0, 0];
    bytes.extend_from_slice(&length.to_be_bytes()[1..]);
    bytes.extend_from_slice(&[COMMAND_AMF0, 0, 0, 0, 0]);
    bytes.extend_from_slice(&[0x5a; 128]);
    bytes
}

#[tokio::test]
async fn a_message_past_the_bound_is_read_past_and_not_kept() {
    let listener = start(|_| {}).await;
    let mut wire = shaken(listener.addr).await;
    // Longer than a connection that has not published may send: read, dropped.
    let long = vec![0x5au8; SETUP_MAX_MESSAGE + 1];
    let message =
        Message { chunk_stream_id: 4, timestamp: 0, type_id: COMMAND_AMF0, stream_id: 0, payload: long.into() };
    assert!(wire.send(&message).await);
    connect(&mut wire, "rtmp://127.0.0.1/live").await;
    // And one that declares the most a header can, and never ends.
    wire.raw(&declared(0x00ff_ffff)).await;
    let ping = Control::UserControl(UserControl::PingRequest(7)).message();
    assert!(wire.send(&ping).await);
    assert_eq!(listener.registry.len(), 1);
}

#[tokio::test]
async fn publish_and_play_are_refused_by_name() {
    let listener = start(|_| {}).await;
    for (word, code) in [("publish", "NetStream.Publish.Failed"), ("play", "NetStream.Play.Failed")] {
        let mut wire = connected(listener.addr).await;
        wire.command(0, &[Amf::Text("createStream"), Amf::Number(2.0), Amf::Null]).await;
        let created = said(&mut wire).await.unwrap();
        assert_eq!(command(&created.payload).unwrap().0, "_result");
        wire.command(1, &[Amf::Text(word), Amf::Number(0.0), Amf::Null, Amf::Text("cam")]).await;
        told_and_closed(&mut wire, code).await;
    }
    eventually("counted", || listener.stats.get(Counter::Refused) == 2).await;
    assert!(listener.registry.is_empty());
}

#[tokio::test]
async fn kick_ends_that_connection() {
    let listener = start(|_| {}).await;
    let mut first = connected(listener.addr).await;
    let id = listener.registry.list()[0].id.clone();
    let _second = connected(listener.addr).await;
    assert!(listener.registry.kick(&id));
    assert!(first.next().await.is_none());
    eventually("counted", || listener.stats.get(Counter::Kicked) == 1).await;
    assert_eq!(listener.registry.len(), 1);
    assert!(listener.registry.get(&id).is_none());
}

#[tokio::test]
async fn stopping_closes_what_is_open_and_frees_the_port() {
    let mut listener = start(|_| {}).await;
    let mut wire = connected(listener.addr).await;
    let mut silent = TcpStream::connect(listener.addr).await.unwrap();
    eventually("both held", || listener.registry.len() == 2).await;
    listener.cancel.cancel();
    tokio::time::timeout(Duration::from_secs(5), &mut listener.task).await.unwrap().unwrap();
    assert!(wire.next().await.is_none());
    closed(&mut silent).await;
    assert_eq!(listener.stats.get(Counter::Shutdown), 2);
    assert!(listener.registry.is_empty());
    let addr = listener.addr;
    drop(start(|config| config.listen = addr).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_does_not_read_is_closed_at_the_write_timeout() {
    let listener = start(|config| {
        config.read_timeout = Duration::from_secs(60);
        config.write_timeout = Duration::from_millis(500);
    })
    .await;
    let wire = connected(listener.addr).await;
    let mut wire = wire;
    // Every ping is answered, and nothing is read here.
    let ping = Control::UserControl(UserControl::PingRequest(1)).message();
    // A thousand a write: Linux holds megabytes of answers before the server's
    // write waits, and one system call a ping does not get there in time on a
    // busy machine.
    let flood = tokio::spawn(async move {
        while wire.send_times(&ping, 1000).await {}
        wire
    });
    eventually("counted", || listener.stats.get(Counter::WriteTimeout) == 1).await;
    flood.abort();
}

/// Runs FFmpeg with `args` and returns what it said as it gave up.
async fn refused_ffmpeg(ffmpeg: &std::path::Path, args: &[&str]) -> String {
    let child = tokio::process::Command::new(ffmpeg)
        .args(["-nostdin", "-v", "error"])
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let output = tokio::time::timeout(TIMEOUT, child.wait_with_output()).await.expect("FFmpeg did not end").unwrap();
    assert!(!output.status.success());
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A relay in front of the listener that reads the registry at the moment the
/// client asks for its message stream: its `connect` has been answered, and
/// the listener cannot have ended the connection yet.
async fn watching_relay(to: SocketAddr, registry: oxrtc_rtmp::ConnRegistry) -> (SocketAddr, Seen) {
    let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = relay.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (client, _) = relay.accept().await.unwrap();
        let server = TcpStream::connect(to).await.unwrap();
        let (mut from_client, mut to_client) = client.into_split();
        let (mut from_server, mut to_server) = server.into_split();
        let back = tokio::spawn(async move { tokio::io::copy(&mut from_server, &mut to_client).await });
        let (mut sent, mut seen) = (Vec::new(), Vec::new());
        let mut buffer = [0u8; 4096];
        while let Ok(n @ 1..) = from_client.read(&mut buffer).await {
            sent.extend_from_slice(&buffer[..n]);
            if seen.is_empty() && sent.windows(12).any(|w| w == b"createStream") {
                seen = registry.list();
            }
            if to_server.write_all(&buffer[..n]).await.is_err() {
                break;
            }
        }
        let _ = back.await;
        seen
    });
    (addr, task)
}

/// What the relay saw in the registry.
type Seen = tokio::task::JoinHandle<Vec<oxrtc_rtmp::ConnInfo>>;

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_connects_is_counted_and_is_told_what_is_not_served() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let listener = start(|_| {}).await;
    let dir = tempfile::tempdir().unwrap();
    let flv = dir.path().join("clip.flv");
    clip(&ffmpeg, &flv).await;
    let (relay, seen) = watching_relay(listener.addr, listener.registry.clone()).await;
    let through = format!("rtmp://{relay}/live/cam");
    let input = flv.to_str().unwrap();
    let said = refused_ffmpeg(&ffmpeg, &["-re", "-i", input, "-c", "copy", "-f", "flv", &through]).await;
    assert!(said.contains("publishing over RTMP is not served"), "{said}");
    let seen = seen.await.unwrap();
    assert_eq!(seen.len(), 1, "FFmpeg was not in the registry");
    assert!(seen[0].user_agent.contains("FMLE") && seen[0].inbound_bytes > 3000, "{seen:?}");
    let url = format!("rtmp://{}/live/cam", listener.addr);
    let said = refused_ffmpeg(&ffmpeg, &["-i", &url, "-f", "null", "-"]).await;
    assert!(said.contains("playing over RTMP is not served"), "{said}");
    eventually("both gone", || listener.registry.is_empty()).await;
    assert_eq!(listener.stats.get(Counter::Connected), 2);
    assert_eq!(listener.stats.get(Counter::Refused), 2);
}
