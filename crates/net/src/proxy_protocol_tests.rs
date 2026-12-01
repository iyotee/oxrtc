// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use tokio::io::AsyncWriteExt;

use super::*;

fn addr(text: &str) -> SocketAddr {
    text.parse().unwrap()
}

#[test]
fn a_version_1_header_names_the_client() {
    let bytes = b"PROXY TCP4 203.0.113.7 192.0.2.1 56324 8554\r\nOPTIONS rtsp://x RTSP/1.0\r\n";
    assert_eq!(parse(bytes), Ok(Parsed::Done { consumed: 45, header: Header::Proxied(addr("203.0.113.7:56324")) }));
    let six = b"PROXY TCP6 2001:db8::7 2001:db8::1 40000 8554\r\n";
    assert_eq!(
        parse(six),
        Ok(Parsed::Done { consumed: six.len(), header: Header::Proxied(addr("[2001:db8::7]:40000")) })
    );
}

#[test]
fn unknown_is_the_proxys_own_connection() {
    assert_eq!(parse(b"PROXY UNKNOWN\r\n"), Ok(Parsed::Done { consumed: 15, header: Header::Local }));
    assert_eq!(
        parse(b"PROXY UNKNOWN ffff::1 ffff::2 1 2\r\n"),
        Ok(Parsed::Done { consumed: 35, header: Header::Local })
    );
}

#[test]
fn a_version_2_header_names_the_client_and_its_tlvs_are_skipped() {
    let bytes = encode_v2(addr("203.0.113.7:56324"), addr("192.0.2.1:8554"), &[0x04, 0, 2, 9, 9]);
    assert_eq!(
        parse(&bytes),
        Ok(Parsed::Done { consumed: bytes.len(), header: Header::Proxied(addr("203.0.113.7:56324")) })
    );
    let six = encode_v2(addr("[2001:db8::7]:40000"), addr("[2001:db8::1]:8554"), &[]);
    assert_eq!(
        parse(&six),
        Ok(Parsed::Done { consumed: six.len(), header: Header::Proxied(addr("[2001:db8::7]:40000")) })
    );
    // Bytes after the header are not its own.
    let mut more = bytes.clone();
    more.extend_from_slice(b"OPTIONS");
    assert_eq!(parse(&more), parse(&bytes));
}

#[test]
fn local_and_other_transports_leave_the_peer_as_it_is() {
    let mut local = V2_SIGNATURE.to_vec();
    local.extend_from_slice(&[0x20, 0x00, 0, 0]);
    assert_eq!(parse(&local), Ok(Parsed::Done { consumed: 16, header: Header::Local }));
    let mut unix = V2_SIGNATURE.to_vec();
    unix.extend_from_slice(&[0x21, 0x31, 0, 2, 1, 2]);
    assert_eq!(parse(&unix), Ok(Parsed::Done { consumed: 18, header: Header::Local }));
    let mut datagram = V2_SIGNATURE.to_vec();
    datagram.extend_from_slice(&[0x21, 0x12, 0, 0]);
    assert_eq!(parse(&datagram), Ok(Parsed::Done { consumed: 16, header: Header::Local }));
}

#[test]
fn every_proper_prefix_of_a_header_asks_for_more() {
    for header in [
        encode_v1(addr("203.0.113.7:1"), addr("192.0.2.1:2")),
        encode_v2(addr("203.0.113.7:1"), addr("192.0.2.1:2"), &[1, 2, 3]),
        encode_v2(addr("[2001:db8::7]:1"), addr("[2001:db8::1]:2"), &[]),
    ] {
        for cut in 0..header.len() {
            match parse(&header[..cut]) {
                Ok(Parsed::Incomplete { need }) => assert!(need > cut && need <= header.len().max(5), "{cut}: {need}"),
                other => panic!("{cut} bytes of {} gave {other:?}", header.len()),
            }
        }
        assert!(matches!(parse(&header), Ok(Parsed::Done { .. })));
    }
}

#[test]
fn what_is_not_a_header_is_refused() {
    for bad in [
        &b"OPTIONS rtsp://x RTSP/1.0\r\n\r\n"[..],
        b"PROXY TCP4 1.2.3.4 5.6.7.8 1\r\n",
        b"PROXY TCP4 1.2.3.4 5.6.7.8 1 2 3\r\n",
        b"PROXY TCP4 ::1 5.6.7.8 1 2\r\n",
        b"PROXY TCP6 1.2.3.4 5.6.7.8 1 2\r\n",
        b"PROXY TCP4 1.2.3.4 5.6.7.8 99999 2\r\n",
        b"PROXY TCP4 1.2.3.4 5.6.7.8 -1 2\r\n",
        b"PROXY UDP4 1.2.3.4 5.6.7.8 1 2\r\n",
        b"PROXY  TCP4 1.2.3.4 5.6.7.8 1 2\r\n",
        b"PROXYTCP4\r\n",
        b"\r\n\r\n\0\r\nQUIT\n\x10\x11\0\x0c",
        b"\r\n\r\n\0\r\nQUIT\n\x23\x11\0\x0cabcdefghijkl",
        b"\r\n\r\n\0\r\nQUIT\n\x21\x41\0\0",
        b"\r\n\r\n\0\r\nQUIT\n\x21\x11\0\x04abcd",
        b"\r\n\r\n\0\r\nQUIT\n\x21\x21\0\x0cabcdefghijkl",
        b"\xff\xff",
    ] {
        assert!(parse(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
    }
}

#[test]
fn a_header_is_bounded() {
    // No end of line within 107 bytes.
    let mut long = b"PROXY TCP4 ".to_vec();
    long.extend(std::iter::repeat_n(b'1', 200));
    assert_eq!(parse(&long), Err(ProxyError::Malformed));
    let mut big = V2_SIGNATURE.to_vec();
    big.extend_from_slice(&[0x21, 0x11]);
    big.extend_from_slice(&u16::try_from(MAX_V2_BODY + 1).unwrap().to_be_bytes());
    assert_eq!(parse(&big), Err(ProxyError::TooLong));
}

#[tokio::test]
async fn read_header_takes_the_header_and_not_one_byte_more() {
    for header in [
        encode_v1(addr("203.0.113.7:1"), addr("192.0.2.1:2")),
        encode_v2(addr("203.0.113.7:1"), addr("192.0.2.1:2"), &[7; 9]),
    ] {
        let (mut client, mut server) = tokio::io::duplex(1024);
        let mut sent = header.clone();
        sent.extend_from_slice(b"OPTIONS rtsp://x RTSP/1.0\r\n\r\n");
        client.write_all(&sent).await.unwrap();
        let read = read_header(&mut server, Duration::from_secs(2)).await.unwrap();
        assert_eq!(read, Header::Proxied(addr("203.0.113.7:1")));
        let mut rest = vec![0u8; 29];
        server.read_exact(&mut rest).await.unwrap();
        assert_eq!(rest, b"OPTIONS rtsp://x RTSP/1.0\r\n\r\n");
    }
}

#[tokio::test]
async fn read_header_gives_up_on_a_silent_peer_a_cut_one_and_a_non_proxy() {
    let (_client, mut server) = tokio::io::duplex(64);
    let started = tokio::time::Instant::now();
    assert!(matches!(read_header(&mut server, Duration::from_millis(100)).await, Err(ReadError::Timeout)));
    assert!(started.elapsed() < Duration::from_secs(2));

    let (mut client, mut server) = tokio::io::duplex(64);
    client.write_all(b"PROXY TCP4 1.2").await.unwrap();
    drop(client);
    assert!(matches!(read_header(&mut server, Duration::from_secs(2)).await, Err(ReadError::Io(_))));

    let (mut client, mut server) = tokio::io::duplex(64);
    client.write_all(b"OPTIONS rtsp://x RTSP/1.0\r\n\r\n").await.unwrap();
    assert!(matches!(
        read_header(&mut server, Duration::from_secs(2)).await,
        Err(ReadError::Refused(ProxyError::Malformed))
    ));
}
