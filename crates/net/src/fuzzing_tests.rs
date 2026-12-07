// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::net::SocketAddr;

use proptest::prelude::*;

use super::*;
use crate::proxy_protocol::{encode_v1, encode_v2};

proptest! {
    #![proptest_config(ProptestConfig { cases: 20_000, ..ProptestConfig::default() })]

    #[test]
    fn any_bytes_are_a_header_or_are_not(data in proptest::collection::vec(any::<u8>(), 0..700)) {
        prop_assert_eq!(proxy_header(&data), Ok(()));
    }

    #[test]
    fn a_header_written_is_a_header_read(
        v6 in any::<bool>(),
        v2 in any::<bool>(),
        a in any::<[u8; 16]>(),
        port in any::<u16>(),
        tlv in proptest::collection::vec(any::<u8>(), 0..64),
        after in proptest::collection::vec(any::<u8>(), 0..40),
    ) {
        let ip = if v6 { std::net::IpAddr::from(a) } else { std::net::IpAddr::from([a[0], a[1], a[2], a[3]]) };
        let client = SocketAddr::new(ip, port);
        let server = SocketAddr::from(([192, 0, 2, 1], 8554));
        let mut bytes = if v2 { encode_v2(client, server, &tlv) } else { encode_v1(client, server) };
        bytes.extend_from_slice(&after);
        prop_assert_eq!(proxy_header(&bytes), Ok(()));
    }

    #[test]
    fn any_headers_keep_the_invariants(data in proptest::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(forwarded_headers(&data), Ok(()));
    }

    #[test]
    fn headers_as_a_proxy_writes_them(
        listed in proptest::collection::vec("(10|192\\.168)\\.[0-9]{1,3}\\.[0-9]{1,3}(/[0-9]{1,2})?", 0..4),
        peer in "(10|192\\.168|203\\.0\\.113)\\.[0-9]{1,3}\\.[0-9]{1,3}",
        hops in proptest::collection::vec("[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}(:[0-9]{1,5})?|unknown|\\[2001:db8::[0-9a-f]{1,3}\\]", 0..8),
    ) {
        let text = format!("{}\0{}\0{}", listed.join("\n"), peer, hops.join(", "));
        prop_assert_eq!(forwarded_headers(text.as_bytes()), Ok(()));
    }

    #[test]
    fn interface_text_random_bytes(data in proptest::collection::vec(any::<u8>(), 0..320)) {
        prop_assert_eq!(interface_text(&data), Ok(()));
    }

    #[test]
    fn interface_text_as_written(
        text in "(all|ALL|default|Default|eth0|lo|wlan0|down0|Ethernet [0-9]|)|(127|192\\.168|10)(\\.[0-9]{1,3}){2,3}|(fe80|fd00|)::[0-9a-f]{0,4}|.{0,300}",
    ) {
        prop_assert_eq!(interface_text(text.as_bytes()), Ok(()));
    }
}

#[test]
fn the_committed_seeds_pass() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    for (target, harness) in [
        ("proxy_header", proxy_header as fn(&[u8]) -> Result<(), String>),
        ("forwarded_headers", forwarded_headers),
        ("interface_text", interface_text),
    ] {
        let dir = root.join(target);
        let seeds: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        assert!(!seeds.is_empty(), "{target}: no seed");
        for seed in seeds {
            assert_eq!(harness(&std::fs::read(&seed).unwrap()), Ok(()), "{}", seed.display());
        }
    }
}

/// Writes the seeds again (`cargo test -p oxrtc-net -- --ignored write_seeds`).
#[test]
#[ignore = "writes fuzz/seeds"]
fn write_seeds() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    let client: SocketAddr = "203.0.113.7:56324".parse().unwrap();
    let client6: SocketAddr = "[2001:db8::7]:40000".parse().unwrap();
    let server: SocketAddr = "192.0.2.1:8554".parse().unwrap();
    let seeds: [(&str, &str, Vec<u8>); 12] = [
        ("interface_text", "all", b"all".to_vec()),
        ("interface_text", "default", b"default".to_vec()),
        ("interface_text", "name", b"eth0".to_vec()),
        ("interface_text", "address", b"192.168.1.5".to_vec()),
        ("interface_text", "ipv6", b"fe80::1".to_vec()),
        ("proxy_header", "v1", encode_v1(client, server)),
        ("proxy_header", "v1_ipv6", encode_v1(client6, server)),
        ("proxy_header", "v2", encode_v2(client, server, &[0x04, 0, 2, 9, 9])),
        ("proxy_header", "v2_ipv6", encode_v2(client6, server, &[])),
        ("proxy_header", "unknown", b"PROXY UNKNOWN\r\nOPTIONS".to_vec()),
        (
            "forwarded_headers",
            "chain",
            b"10.0.0.0/8\n192.168.0.0/16\0 10.0.0.1\x006.6.6.6, 203.0.113.7, 10.0.0.2".to_vec(),
        ),
        ("forwarded_headers", "rfc7239", b"10.0.0.1\x0010.0.0.1\0\0for=\"[2001:db8::1]:4711\";proto=https".to_vec()),
    ];
    for (target, name, bytes) in seeds {
        let dir = root.join(target);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), bytes).unwrap();
    }
}
