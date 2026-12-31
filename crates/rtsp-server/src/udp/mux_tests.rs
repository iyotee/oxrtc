use std::net::Ipv4Addr;
use std::time::Duration;

use bytes::Bytes;

use super::rtcp::tests::{goodbye, receiver_report};
use super::*;
use crate::outbox::outbox;

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn settings() -> UdpSettings {
    UdpSettings::new(SocketAddr::new(LOCAL, 0))
}

async fn started() -> (Arc<Mux>, CancellationToken) {
    let mux = Arc::new(Mux::bind(&settings()).unwrap());
    let cancel = CancellationToken::new();
    tokio::spawn(mux.clone().run(cancel.clone()));
    (mux, cancel)
}

/// A client: its RTP and RTCP sockets.
async fn client() -> (UdpSocket, UdpSocket) {
    (UdpSocket::bind((LOCAL, 0)).await.unwrap(), UdpSocket::bind((LOCAL, 0)).await.unwrap())
}

fn ports(client: &(UdpSocket, UdpSocket)) -> (u16, u16) {
    (client.0.local_addr().unwrap().port(), client.1.local_addr().unwrap().port())
}

async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what}");
}

fn frame(channel: u8, payload: &[u8]) -> Bytes {
    let mut out = vec![b'$', channel];
    out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    out.extend_from_slice(payload);
    Bytes::from(out)
}

#[tokio::test]
async fn the_pair_is_an_even_port_and_the_next() {
    for _ in 0..5 {
        let mux = Mux::bind(&settings()).unwrap();
        let (rtp, rtcp) = mux.ports();
        assert_eq!(rtp % 2, 0, "{rtp}");
        assert_eq!(rtcp, rtp + 1);
    }
}

#[tokio::test]
async fn a_pair_taken_is_an_error_naming_nothing_else() {
    let first = Mux::bind(&settings()).unwrap();
    let again = UdpSettings::new(SocketAddr::new(LOCAL, first.ports().0));
    assert!(Mux::bind(&again).is_err());
}

#[tokio::test]
async fn a_report_from_the_client_about_our_stream_is_taken() {
    let (mux, cancel) = started().await;
    let client = client().await;
    let session = Session::new();
    let _registered = mux.register(LOCAL, ports(&client), 0xAA, &session).unwrap();
    client.1.send_to(&receiver_report(7, 0xAA, 5, 2, 30), (LOCAL, mux.ports().1)).await.unwrap();
    eventually("the report was taken", || session.last_report().is_some()).await;
    assert_eq!(session.stats().reports, 1);
    assert_eq!(mux.stats().reports, 1);
    cancel.cancel();
}

#[tokio::test]
async fn a_goodbye_ends_the_session() {
    let (mux, cancel) = started().await;
    let client = client().await;
    let session = Session::new();
    let _registered = mux.register(LOCAL, ports(&client), 0xAA, &session).unwrap();
    let mut compound = receiver_report(7, 0xAA, 0, 0, 0);
    compound.extend(goodbye(&[7]));
    client.1.send_to(&compound, (LOCAL, mux.ports().1)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), session.bye.cancelled()).await.unwrap();
    assert_eq!(mux.stats().goodbyes, 1);
    cancel.cancel();
}

#[tokio::test]
async fn datagrams_from_strangers_and_about_other_streams_change_nothing() {
    let (mux, cancel) = started().await;
    let client = client().await;
    let stranger = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    let session = Session::new();
    let _registered = mux.register(LOCAL, ports(&client), 0xAA, &session).unwrap();
    // A report from a port no session listens on, to either socket.
    stranger.send_to(&receiver_report(7, 0xAA, 0, 0, 0), (LOCAL, mux.ports().1)).await.unwrap();
    stranger.send_to(b"hole punch", (LOCAL, mux.ports().0)).await.unwrap();
    // The client's own port, about a stream it was not sent, then not RTCP.
    client.1.send_to(&receiver_report(7, 0xBB, 0, 0, 0), (LOCAL, mux.ports().1)).await.unwrap();
    client.1.send_to(b"not rtcp at all", (LOCAL, mux.ports().1)).await.unwrap();
    client.0.send_to(&[0xCE, 0xFA, 0xED, 0xFE], (LOCAL, mux.ports().0)).await.unwrap();
    eventually("all five were read", || mux.stats().received == 5).await;
    let stats = mux.stats();
    assert_eq!((stats.strangers, stats.foreign, stats.malformed, stats.punches), (2, 1, 1, 1));
    assert!(session.last_report().is_none());
    assert!(!session.bye.is_cancelled());
    cancel.cancel();
}

#[tokio::test]
async fn a_client_that_leaves_frees_its_ports() {
    let (mux, cancel) = started().await;
    let client = client().await;
    let session = Session::new();
    let registered = mux.register(LOCAL, ports(&client), 0xAA, &session).unwrap();
    assert_eq!(mux.registered(), 1);
    assert!(mux.register(LOCAL, ports(&client), 0xBB, &Session::new()).is_err());
    drop(registered);
    assert_eq!(mux.registered(), 0);
    cancel.cancel();
}

#[tokio::test]
async fn packets_go_to_the_clients_ports_by_channel() {
    let (mux, cancel) = started().await;
    let client = client().await;
    let (out, inbox) = outbox(16, usize::MAX);
    let destination = Destination { rtp_channel: 0, rtcp_channel: 1, ip: LOCAL, ports: ports(&client) };
    spawn_sender(&mux, inbox, vec![destination]);
    assert!(out.try_media(frame(0, b"an rtp packet")));
    assert!(out.try_media(frame(1, b"a sender report")));
    // A channel no track owns goes nowhere.
    assert!(out.try_media(frame(9, b"stray")));
    let mut buffer = [0u8; 64];
    let (n, from) =
        tokio::time::timeout(Duration::from_secs(2), client.0.recv_from(&mut buffer)).await.unwrap().unwrap();
    assert_eq!(buffer.get(..n), Some(&b"an rtp packet"[..]));
    assert_eq!(from.port(), mux.ports().0, "media comes from the RTP socket");
    let (n, from) =
        tokio::time::timeout(Duration::from_secs(2), client.1.recv_from(&mut buffer)).await.unwrap().unwrap();
    assert_eq!(buffer.get(..n), Some(&b"a sender report"[..]));
    assert_eq!(from.port(), mux.ports().1, "reports come from the RTCP socket");
    eventually("the queue emptied", || out.has_room()).await;
    assert_eq!(mux.stats().sent, 2);
    cancel.cancel();
}

#[tokio::test]
async fn a_datagram_over_the_cap_is_dropped_and_counted() {
    let mux = Arc::new(Mux::bind(&UdpSettings { max_datagram: 300, ..settings() }).unwrap());
    let client = client().await;
    let (out, inbox) = outbox(16, usize::MAX);
    spawn_sender(&mux, inbox, vec![Destination { rtp_channel: 0, rtcp_channel: 1, ip: LOCAL, ports: ports(&client) }]);
    assert!(out.try_media(frame(0, &[0; 301])));
    assert!(out.try_media(frame(0, &[1; 300])));
    let mut buffer = [0u8; 400];
    let (n, _) = tokio::time::timeout(Duration::from_secs(2), client.0.recv_from(&mut buffer)).await.unwrap().unwrap();
    assert_eq!(n, 300);
    assert_eq!(mux.stats().dropped_big, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flood_of_a_stranger_costs_counts_and_not_memory_or_the_sessions() {
    let (mux, cancel) = started().await;
    let client = client().await;
    let session = Session::new();
    let _registered = mux.register(LOCAL, ports(&client), 0xAA, &session).unwrap();
    let target = (LOCAL, mux.ports().1);
    // 200 000 datagrams from a stranger, from a thread of their own.
    let flood = tokio::task::spawn_blocking(move || {
        let stranger = std::net::UdpSocket::bind((LOCAL, 0)).unwrap();
        let junk = receiver_report(1, 0xAA, 0, 0, 0);
        for _ in 0..200_000 {
            let _ = stranger.send_to(&junk, target);
        }
    });
    // The session's own report is taken among them, as it is sent again.
    for _ in 0..200 {
        client.1.send_to(&receiver_report(7, 0xAA, 0, 0, 0), target).await.unwrap();
        if session.last_report().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(session.last_report().is_some(), "the session's report was lost in the flood");
    flood.await.unwrap();
    eventually("the flood was read", || mux.stats().strangers > 1000).await;
    // Nothing of the stranger was kept: one registration, as before.
    assert_eq!(mux.registered(), 1);
    cancel.cancel();
}

#[tokio::test]
async fn a_datagram_that_filled_the_read_buffer_was_cut_and_is_not_published() {
    let mux = Mux::bind(&settings()).unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let clock = std::num::NonZeroU32::new(90_000).unwrap();
    let track = TrackIn::new(inbound::Uplink::new(), 0, tx, clock);
    let _held = mux.register_publisher(LOCAL, (4000, 4001), Some(track)).unwrap();
    let from = SocketAddr::new(LOCAL, 4000);
    // What a datagram larger than the buffer is read as where the system
    // cuts it (Linux): its first `READ_BUFFER` bytes.
    let mut cut = vec![0x80, 96, 0, 1];
    cut.resize(READ_BUFFER, 0);
    mux.take(from, &cut, false);
    assert!(rx.try_recv().is_err(), "a cut datagram was published");
    assert_eq!(mux.stats().published_malformed, 1);
    cut.truncate(READ_BUFFER - 1);
    mux.take(from, &cut, false);
    assert!(rx.try_recv().is_ok());
}
