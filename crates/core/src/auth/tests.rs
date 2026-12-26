use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use futures_util::FutureExt;
use proptest::prelude::*;

use super::*;

fn ip(text: &str) -> IpAddr {
    text.parse().expect("an address")
}

/// What each entry of a list reads as, or `None` when it is refused.
const NETWORKS: &[(&str, Option<&str>)] = &[
    ("192.168.1.0/24", Some("192.168.1.0/24")),
    ("192.168.1.77/24", Some("192.168.1.0/24")),
    ("192.168.1.77", Some("192.168.1.77/32")),
    ("192.168.1.77/32", Some("192.168.1.77/32")),
    ("0.0.0.0/0", Some("0.0.0.0/0")),
    ("1.2.3.4/0", Some("0.0.0.0/0")),
    ("255.255.255.255/32", Some("255.255.255.255/32")),
    ("10.0.0.0/8", Some("10.0.0.0/8")),
    ("10.255.255.255/8", Some("10.0.0.0/8")),
    ("172.16.0.0/12", Some("172.16.0.0/12")),
    ("172.31.255.1/12", Some("172.16.0.0/12")),
    ("127.0.0.1", Some("127.0.0.1/32")),
    ("127.0.0.0/8", Some("127.0.0.0/8")),
    ("192.168.1.0/25", Some("192.168.1.0/25")),
    ("192.168.1.200/25", Some("192.168.1.128/25")),
    ("::1", Some("::1/128")),
    ("::1/128", Some("::1/128")),
    ("::/0", Some("::/0")),
    ("::", Some("::/128")),
    ("fd00::/8", Some("fd00::/8")),
    ("fdff::1/8", Some("fd00::/8")),
    ("2001:db8::/32", Some("2001:db8::/32")),
    ("2001:db8:ffff::1/32", Some("2001:db8::/32")),
    ("2001:DB8::1", Some("2001:db8::1/128")),
    ("fe80::1/10", Some("fe80::/10")),
    ("2001:db8::1/64", Some("2001:db8::/64")),
    ("::ffff:192.168.1.5", Some("192.168.1.5/32")),
    ("::ffff:c0a8:0105", Some("192.168.1.5/32")),
    ("::ffff:192.168.1.5/128", Some("192.168.1.5/32")),
    ("::ffff:192.168.1.0/120", Some("192.168.1.0/24")),
    ("::ffff:0.0.0.0/96", Some("0.0.0.0/0")),
    ("::ffff:192.168.1.5/64", Some("::/64")),
    ("::ffff:192.168.1.5/95", Some("::fffe:0:0/95")),
    ("", None),
    (" ", None),
    ("/", None),
    ("/24", None),
    ("192.168.1.0/", None),
    ("192.168.1.0/33", None),
    ("192.168.1.0/-1", None),
    ("192.168.1.0/+8", None),
    ("192.168.1.0/ 8", None),
    ("192.168.1.0/8/8", None),
    ("192.168.1.0/008x", None),
    ("192.168.1.0/1000", None),
    ("::1/129", None),
    ("256.0.0.1", None),
    ("1.2.3", None),
    ("1.2.3.4.5", None),
    ("01.02.03.04", None),
    ("1.2.3.4 ", None),
    (" 1.2.3.4", None),
    ("localhost", None),
    ("fe80::1%eth0", None),
    ("[::1]", None),
    ("::1::2", None),
    ("12345::", None),
    ("1.2.3.4,5.6.7.8", None),
    ("any", None),
    ("0x7f000001", None),
    ("\u{0661}.\u{0662}.1.1", None),
];

#[test]
fn a_table_of_entries_reads_as_each_row_says() {
    assert!(NETWORKS.len() >= 60, "the table is the contract: {} rows", NETWORKS.len());
    for (entry, expected) in NETWORKS {
        let got = entry.parse::<IpNet>().ok().map(|net| net.to_string());
        assert_eq!(got.as_deref(), *expected, "entry {entry:?}");
    }
}

#[test]
fn a_refusal_never_quotes_the_entry() {
    for entry in ["not an address with a secret", "1.2.3.4/secret", &"x".repeat(80)] {
        let message = entry.parse::<IpNet>().expect_err("refused").to_string();
        assert!(!message.contains("secret") && !message.contains("xxx"), "{message}");
    }
    assert_eq!("".parse::<IpNet>(), Err(IpNetError::Empty));
    assert_eq!("1".repeat(46).parse::<IpNet>(), Err(IpNetError::TooLong));
    assert_eq!("1".repeat(45).parse::<IpNet>(), Err(IpNetError::BadAddress));
}

#[test]
fn a_mapped_peer_is_the_ipv4_address_it_maps() {
    let net: IpNet = "192.168.1.0/24".parse().unwrap();
    assert!(net.contains(ip("192.168.1.5")));
    assert!(net.contains(ip("::ffff:192.168.1.5")));
    assert!(!net.contains(ip("192.168.2.5")));
    assert!(!net.contains(ip("::ffff:192.168.2.5")));
    let six: IpNet = "::ffff:192.168.1.0/120".parse().unwrap();
    assert!(six.contains(ip("192.168.1.99")));
    let loopback: IpNet = "::1".parse().unwrap();
    assert!(loopback.contains(ip("::1")) && !loopback.contains(ip("127.0.0.1")));
    let everything: IpNet = "0.0.0.0/0".parse().unwrap();
    assert!(everything.contains(ip("8.8.8.8")) && !everything.contains(ip("2001:db8::1")), "families do not mix");
}

#[test]
fn a_list_names_the_index_of_the_entry_it_refuses_and_nothing_more() {
    let error = IpNets::parse(["10.0.0.0/8", "192.168.1.0/24", "oops secret"]).unwrap_err();
    assert_eq!(error, IpNetsError::Entry { index: 2, error: IpNetError::BadAddress });
    assert_eq!(error.to_string(), "entry 2: not an IP address");
    let sixty_four = vec!["10.0.0.0/8"; MAX_NETWORKS];
    assert_eq!(IpNets::parse(sixty_four.iter().copied()).unwrap().as_slice().len(), 64);
    let sixty_five = vec!["10.0.0.0/8"; MAX_NETWORKS + 1];
    assert_eq!(IpNets::parse(sixty_five.iter().copied()), Err(IpNetsError::TooMany));
}

#[test]
fn an_empty_list_allows_every_address_and_contains_nobody() {
    let none = IpNets::parse([]).unwrap();
    assert!(none.is_empty() && none.allows(ip("203.0.113.9")) && !none.contains(ip("203.0.113.9")));
    let some = IpNets::parse(["10.0.0.0/8"]).unwrap();
    assert!(some.allows(ip("10.1.2.3")) && !some.allows(ip("11.1.2.3")));
}

proptest! {
    #[test]
    fn what_a_network_prints_parses_back_to_it(a in any::<[u8; 4]>(), prefix in 0u8..=32) {
        let net = IpNet::new(IpAddr::from(a), prefix).unwrap();
        prop_assert_eq!(net.to_string().parse::<IpNet>(), Ok(net));
    }

    #[test]
    fn what_a_v6_network_prints_parses_back_to_it(a in any::<[u8; 16]>(), prefix in 0u8..=128) {
        let net = IpNet::new(IpAddr::from(a), prefix).unwrap();
        prop_assert_eq!(net.to_string().parse::<IpNet>(), Ok(net));
    }

    #[test]
    fn contains_agrees_with_the_mask_of_the_standard_library(net in any::<[u8; 4]>(), prefix in 0u8..=32, probe in any::<[u8; 4]>()) {
        let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
        let expected = u32::from_be_bytes(net) & mask == u32::from_be_bytes(probe) & mask;
        let network = IpNet::new(IpAddr::from(net), prefix).unwrap();
        prop_assert_eq!(network.contains(IpAddr::from(probe)), expected);
        let mapped = IpAddr::V6(std::net::Ipv4Addr::from(probe).to_ipv6_mapped());
        prop_assert_eq!(network.contains(mapped), expected);
    }

    #[test]
    fn contains_agrees_with_the_mask_for_v6(net in any::<[u8; 16]>(), prefix in 0u8..=128, probe in any::<[u8; 16]>()) {
        let mask = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
        let network = IpNet::new(IpAddr::from(net), prefix).unwrap();
        let (n, p) = (u128::from_be_bytes(net), u128::from_be_bytes(probe));
        // A mapped network of 96 bits or more is an IPv4 network: only the
        // IPv4 reading of the probe is compared there.
        if std::net::Ipv6Addr::from(net).to_ipv4_mapped().is_none() || prefix < 96 {
            let probe_v6 = std::net::Ipv6Addr::from(probe);
            if probe_v6.to_ipv4_mapped().is_none() {
                prop_assert_eq!(network.contains(IpAddr::V6(probe_v6)), n & mask == p & mask);
            }
        }
    }

    #[test]
    fn no_text_makes_parse_panic(text in ".{0,80}") {
        let _ = text.parse::<IpNet>();
    }
}

#[test]
fn the_ten_actions_have_names_that_parse_back() {
    assert_eq!(Action::ALL.len(), 10);
    for action in Action::ALL {
        assert_eq!(Action::parse(action.as_str()), Some(action));
    }
    for bad in ["", "Read", "READ", "read ", "write", "stream"] {
        assert_eq!(Action::parse(bad), None, "{bad:?}");
    }
    let names: Vec<_> = Action::ALL.iter().map(|a| a.as_str()).collect();
    assert_eq!(
        names,
        ["publish", "read", "playback", "api", "metrics", "pprof", "streams", "config", "talk", "record"]
    );
}

#[test]
fn the_actions_that_name_a_stream_are_the_six_that_need_a_path() {
    let with: Vec<_> = Action::ALL.into_iter().filter(|a| a.needs_path()).collect();
    assert_eq!(with, [Action::Publish, Action::Read, Action::Playback, Action::Streams, Action::Talk, Action::Record]);
}

#[test]
fn api_covers_what_it_does_and_nothing_else() {
    for held in Action::ALL {
        for asked in Action::ALL {
            let expected = held == asked
                || (held == Action::Api
                    && matches!(asked, Action::Streams | Action::Config | Action::Talk | Action::Record));
            assert_eq!(held.covers(asked), expected, "{held:?} covers {asked:?}");
        }
    }
    assert!(!Action::Api.covers(Action::Read), "MediaMTX's api grants no read");
    assert!(!Action::Config.covers(Action::Api) && !Action::Read.covers(Action::Playback));
}

#[test]
fn the_wire_names_of_the_protocols_are_mediamtxs_and_api_actions_send_none() {
    let names: Vec<_> = Protocol::ALL.iter().map(|p| p.as_str()).collect();
    assert_eq!(names, ["rtsp", "rtmp", "hls", "webrtc", "srt", "moq", "http"]);
    for protocol in Protocol::ALL {
        assert_eq!(Protocol::parse(protocol.as_str()), Some(protocol));
        assert_eq!(protocol.wire(Action::Read), protocol.as_str());
        for action in [Action::Api, Action::Metrics, Action::Pprof, Action::Config] {
            assert_eq!(protocol.wire(action), "");
        }
    }
    assert_eq!(Protocol::parse("RTSP"), None);
}

struct OnlyRead;

impl Scope for OnlyRead {
    fn allows(&self, action: Action, path: &str, protocol: Protocol) -> bool {
        action == Action::Read && path.starts_with("cam") && protocol == Protocol::Hls
    }

    fn actions(&self) -> Vec<Action> {
        vec![Action::Read]
    }
}

#[test]
fn a_grant_answers_from_its_scope_with_the_protocol_it_was_given_for() {
    let grant = Grant::new("alice", None, Protocol::Hls, Arc::new(OnlyRead), 7);
    assert!(grant.allows(Action::Read, "cam1"));
    assert!(!grant.allows(Action::Read, "door"));
    assert!(!grant.allows(Action::Publish, "cam1"));
    assert_eq!(grant.actions(), [Action::Read]);
    assert_eq!((grant.generation(), grant.protocol(), &*grant.user), (7, Protocol::Hls, "alice"));
    let rtsp = Grant::new("alice", None, Protocol::Rtsp, Arc::new(OnlyRead), 7);
    assert!(!rtsp.allows(Action::Read, "cam1"), "the scope reads the protocol of the grant");
}

#[test]
fn allow_all_grants_anonymous_everything() {
    let request = AuthRequest::new(Action::Publish, "x", Protocol::Rtmp, ip("203.0.113.9"));
    let grant = AllowAll.authorize(&request).now_or_never().expect("ready").expect("granted");
    assert_eq!(&*grant.user, "anonymous");
    for action in Action::ALL {
        assert!(grant.allows(action, "any"), "{action:?}");
    }
    assert!(AllowAll.is_current(&grant));
    assert_eq!(
        AllowAll.challenge(Protocol::Rtsp),
        Challenge { basic: false, digest: false, bearer: false, realm: "oxrtc" }
    );
}

#[test]
fn no_debug_output_shows_a_secret() {
    let request = AuthRequest::new(Action::Read, "cam1", Protocol::Hls, ip("10.0.0.1"))
        .with_credentials(Credentials::Password { user: "alice".into(), pass: "hunter2-pass".into() });
    let text = format!("{request:?}");
    assert!(text.contains("Password(\"alice\", ***)") && !text.contains("hunter2"), "{text}");
    let token = format!("{:?}", Credentials::Token("tok-secret-abc".into()));
    assert_eq!(token, "Token(***)");
    let digest = Credentials::Digest(Box::new(DigestResponse {
        username: "bob".into(),
        realm: "oxrtc".into(),
        nonce: "n".into(),
        uri: "/cam".into(),
        method: "DESCRIBE".into(),
        response: "0123456789abcdef".into(),
        qop: None,
        nc: None,
        cnonce: None,
        algorithm: DigestAlgorithm::Md5,
    }));
    let text = format!("{digest:?} {digest:#?}");
    assert!(text.contains("bob") && !text.contains("0123456789abcdef"), "{text}");
    assert_eq!(format!("{:?}", Credentials::ProxyUser("carol".into())), "ProxyUser(\"carol\")");
}

#[test]
fn a_denial_carries_what_the_listener_does_with_it() {
    let refused = Denied::credentials("wrong");
    assert_eq!((refused.kind, refused.ask_credentials, refused.pause), (DenyKind::Credentials, false, REFUSAL_PAUSE));
    assert_eq!(REFUSAL_PAUSE, Duration::from_millis(250));
    let ask = Denied::ask("no credential");
    assert!(ask.ask_credentials && ask.pause.is_zero());
    let banned = Denied::banned(Duration::from_secs(300), "5 failures");
    assert_eq!(
        (banned.kind, banned.retry_after, banned.pause),
        (DenyKind::Banned, Some(Duration::from_secs(300)), Duration::ZERO)
    );
    let down = Denied::unavailable(Duration::from_secs(5), "backend down");
    assert_eq!((down.kind, down.retry_after), (DenyKind::Unavailable, Some(Duration::from_secs(5))));
    assert_eq!(Denied::expired("token").kind, DenyKind::Expired);
    assert_eq!(refused.to_string(), "refused: wrong");
}

#[test]
fn a_detail_is_cut_at_256_bytes_on_a_character_boundary() {
    assert_eq!(Denied::credentials(&"a".repeat(1000)).detail.len(), 256);
    let long = "é".repeat(200);
    let cut = Denied::credentials(&long).detail;
    assert!(cut.len() <= 256 && cut.chars().all(|c| c == 'é'), "{}", cut.len());
}

#[tokio::test(start_paused = true)]
async fn a_grant_expires_when_it_ends_and_never_when_it_has_no_end() {
    let ends =
        Grant::new("t", Some(SystemTime::now() + Duration::from_secs(30)), Protocol::Http, Arc::new(OnlyRead), 0);
    let mut expired = ends.expired();
    assert!(futures_util::future::poll_immediate(&mut expired).await.is_none());
    tokio::time::advance(Duration::from_secs(29)).await;
    assert!(futures_util::future::poll_immediate(&mut expired).await.is_none(), "29 s: not yet");
    tokio::time::advance(Duration::from_secs(2)).await;
    tokio::time::timeout(Duration::from_secs(1), expired).await.expect("ends at its time");

    let past = Grant::new("t", Some(SystemTime::now() - Duration::from_secs(1)), Protocol::Http, Arc::new(OnlyRead), 0);
    past.expired().now_or_never().expect("a grant already past ends at once");

    let never = Grant::new("t", None, Protocol::Http, Arc::new(OnlyRead), 0);
    let mut forever = never.expired();
    tokio::time::advance(Duration::from_secs(10 * 365 * 24 * 3600)).await;
    assert!(futures_util::future::poll_immediate(&mut forever).await.is_none());
}
