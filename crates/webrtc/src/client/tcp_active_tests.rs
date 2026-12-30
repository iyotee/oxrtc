use tokio::net::TcpListener;

use super::*;

const PASSIVE: &str = "a=candidate:1 1 tcp 1671430143 192.0.2.7 8189 typ host tcptype passive";

#[test]
fn only_a_passive_tcp_candidate_is_one_to_connect_to() {
    let addr = "192.0.2.7:8189".parse().ok();
    assert_eq!(passive_tcp(PASSIVE), addr);
    // pion writes its own attributes behind.
    assert_eq!(passive_tcp(&format!("{PASSIVE} generation 0 ufrag x")), addr);
    for other in [
        "candidate:1 1 udp 1 192.0.2.7 8189 typ host",
        "candidate:1 1 tcp 1 192.0.2.7 9 typ host tcptype active",
        "candidate:1 1 tcp 1 192.0.2.7 8189 typ host tcptype so",
        "candidate:1 1 tcp 1 192.0.2.7 8189 typ host",
        "candidate:1 1 tcp 1 192.0.2.7 0 typ host tcptype passive",
        "candidate:1 1 tcp 1 camera.local 8189 typ host tcptype passive",
        "candidate:1 1 tcp",
        "a=mid:0",
    ] {
        assert_eq!(passive_tcp(other), None, "{other}");
    }
    assert!(is_udp("candidate:1 1 UDP 1 192.0.2.7 8189 typ host") && !is_udp(PASSIVE));
}

#[tokio::test]
async fn a_connection_opens_at_its_time_carries_frames_both_ways_and_says_when_it_ends() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote = listener.local_addr().unwrap();
    let mut links = TcpLinks::new(Vec::new(), false);
    let now = Instant::now();
    links.connect(now, &[remote]);
    assert!(links.tried.is_empty(), "nothing before it is armed");
    links.arm(now + Duration::from_secs(1));
    links.connect(now, &[remote]);
    assert!(links.tried.is_empty() && links.wake(now).is_some(), "nothing before its time");
    links.connect(now + Duration::from_secs(1), &[remote, remote]);
    assert_eq!(links.tried.len(), 1, "once per candidate");
    let (mut peer, from) = listener.accept().await.unwrap();
    let TcpEvent::Open { local } = links.event().await else { panic!("open first") };
    assert_eq!(local, from);
    links.send(local, remote, b"abc");
    let mut got = [0u8; 5];
    peer.read_exact(&mut got).await.unwrap();
    assert_eq!(got, [0, 3, b'a', b'b', b'c']);
    peer.write_all(&[0, 2, b'h']).await.unwrap();
    peer.write_all(b"i").await.unwrap();
    let TcpEvent::Frame { data, .. } = links.event().await else { panic!("a frame") };
    assert_eq!(data, b"hi");
    drop(peer);
    let TcpEvent::Closed { local: Some(gone), .. } = links.event().await else { panic!("closed") };
    assert_eq!(gone, local);
    assert!(links.writers.is_empty());
}

#[tokio::test]
async fn a_session_tries_eight_candidates_at_most_and_a_refused_one_is_said() {
    let free = |()| std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr());
    let remotes: Vec<SocketAddr> = [(); MAX_ATTEMPTS + 2].map(free).into_iter().filter_map(Result::ok).collect();
    let mut links = TcpLinks::new(Vec::new(), false);
    let now = Instant::now();
    links.arm(now);
    links.connect(now, &remotes);
    assert_eq!(links.tried.len(), MAX_ATTEMPTS);
    let TcpEvent::Closed { local: None, .. } = links.event().await else { panic!("nothing listens there") };
}

#[tokio::test]
async fn filters_that_allow_no_address_of_the_family_open_nothing() {
    let mut links = TcpLinks::new(vec!["192.0.2.1".parse().unwrap()], true);
    let now = Instant::now();
    links.arm(now);
    links.connect(now, &["127.0.0.1:9".parse().unwrap()]);
    assert!(links.tasks.is_empty(), "a loopback candidate needs a loopback address");
    links.disarm();
    assert_eq!(links.wake(now), None);
}
