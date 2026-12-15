use super::digest::{DIGEST, Side, find, sign, sign_reply};
use super::*;

/// Both ends against each other, `step` bytes at a time.
fn run(mut client: ClientHandshake, c0c1: Vec<u8>, step: usize) -> (ClientHandshake, ServerHandshake, usize, usize) {
    let mut server = ServerHandshake::new(7);
    let mut to_server = c0c1;
    let mut to_client = Vec::new();
    let (mut server_read, mut client_read) = (0, 0);
    let (mut sent_server, mut sent_client) = (to_server.len(), 0);
    while !(server.is_done() && client.is_done()) {
        let before = (server_read, client_read);
        let piece = &to_server[server_read..to_server.len().min(server_read + step)];
        let had = to_client.len();
        server_read += server.advance(piece, &mut to_client).unwrap();
        sent_client += to_client.len() - had;
        let piece = &to_client[client_read..to_client.len().min(client_read + step)];
        let had = to_server.len();
        client_read += client.advance(piece, &mut to_server).unwrap();
        sent_server += to_server.len() - had;
        assert_ne!(before, (server_read, client_read), "the handshake stalled");
    }
    assert_eq!((server_read, client_read), (SIDE_BYTES, SIDE_BYTES));
    (client, server, sent_server, sent_client)
}

#[test]
fn a_plain_client_and_this_server_finish() {
    for step in [1, 7, 1536, 4000] {
        let mut out = Vec::new();
        let client = ClientHandshake::plain(1, &mut out).unwrap();
        let (client, server, to_server, to_client) = run(client, out, step);
        assert_eq!((client.server_form(), server.form()), (Form::Plain, Form::Plain));
        assert_eq!((client.signature_verified(), server.signature_verified()), (None, None));
        assert_eq!((to_server, to_client), (SIDE_BYTES, SIDE_BYTES));
    }
}

#[test]
fn a_digest_client_is_answered_in_its_scheme_and_both_signatures_verify() {
    for scheme in Scheme::ALL {
        for step in [1, 977, 4000] {
            let mut out = Vec::new();
            let client = ClientHandshake::digest(1, scheme, &mut out).unwrap();
            let (client, server, ..) = run(client, out, step);
            assert_eq!(server.form(), Form::Digest(scheme));
            assert_eq!(client.server_form(), Form::Digest(scheme));
            assert_eq!(server.signature_verified(), Some(true), "C2");
            assert_eq!(client.signature_verified(), Some(true), "S2");
        }
    }
}

#[test]
fn the_server_sends_s0_before_c1_and_s2_echoes_a_plain_c1() {
    let mut server = ServerHandshake::new(42);
    let mut out = Vec::new();
    assert_eq!(server.advance(&[VERSION], &mut out), Ok(1));
    assert_eq!(out, [VERSION]);
    let c1: Vec<u8> = (0..PACKET).map(|i| (i % 251) as u8).map(|b| b.wrapping_mul(7)).collect();
    let mut c1 = c1;
    c1[4..8].fill(0);
    assert_eq!(server.advance(&c1, &mut out), Ok(PACKET));
    assert_eq!(out.len(), SIDE_BYTES);
    assert_eq!(&out[1..5], 42u32.to_be_bytes());
    assert_eq!(&out[5..9], [0; 4]);
    assert_eq!(&out[1 + PACKET..], c1.as_slice());
    assert!(!server.is_done());
    // Whatever C2 says, then the chunk stream's bytes are left alone.
    let mut rest = vec![0u8; PACKET];
    rest.extend_from_slice(b"chunks");
    assert_eq!(server.advance(&rest, &mut out), Ok(PACKET));
    assert!(server.is_done());
    assert_eq!(server.advance(b"chunks", &mut out), Ok(0));
    assert_eq!(out.len(), SIDE_BYTES);
}

#[test]
fn a_version_that_is_not_zero_with_no_digest_gets_the_plain_answer() {
    let mut server = ServerHandshake::new(0);
    let mut out = Vec::new();
    let mut c0c1 = vec![VERSION];
    c0c1.extend_from_slice(&[0; 4]);
    c0c1.extend_from_slice(&[9, 0, 124, 2]);
    c0c1.resize(1 + PACKET, 0x55);
    server.advance(&c0c1, &mut out).unwrap();
    assert_eq!(server.form(), Form::Plain);
    assert_eq!(&out[1 + PACKET..], &c0c1[1..]);
}

#[test]
fn encrypted_and_foreign_versions_are_named() {
    for version in [6, 8, 9] {
        let error = ServerHandshake::new(0).advance(&[version], &mut Vec::new()).unwrap_err();
        assert_eq!(error, HandshakeError::Encrypted(version));
        assert!(error.to_string().contains("RTMPE"));
    }
    // An HTTP request on the RTMP port.
    let error = ServerHandshake::new(0).advance(b"GET / HTTP/1.1\r\n", &mut Vec::new()).unwrap_err();
    assert_eq!(error, HandshakeError::Version(b'G'));
    let mut client = ClientHandshake::plain(0, &mut Vec::new()).unwrap();
    assert_eq!(client.advance(&[6], &mut Vec::new()), Err(HandshakeError::Encrypted(6)));
}

#[test]
fn a_digest_client_takes_a_plain_server() {
    let mut out = Vec::new();
    let mut client = ClientHandshake::digest(0, Scheme::DigestFirst, &mut out).unwrap();
    let mut s = vec![VERSION];
    s.extend_from_slice(&[0; PACKET]);
    let mut sent = Vec::new();
    client.advance(&s, &mut sent).unwrap();
    assert_eq!(sent, vec![0; PACKET], "C2 echoes a plain S1");
    client.advance(&[1; PACKET], &mut sent).unwrap();
    assert!(client.is_done());
    assert_eq!((client.server_form(), client.signature_verified()), (Form::Plain, None));
}

/// The digest stands where the four bytes of its block say, and nowhere else.
#[test]
fn a_digest_is_found_where_its_offset_bytes_point() {
    let mut packet = [0u8; PACKET];
    for (i, byte) in packet.iter_mut().enumerate() {
        *byte = (i * 31 % 256) as u8;
    }
    // Four offset bytes that add up past the modulus: 4 * 255 % 728 = 292.
    packet[8..12].fill(255);
    assert_eq!(Scheme::DigestFirst.position(&packet), 12 + 292);
    packet[772..776].fill(255);
    assert_eq!(Scheme::KeyFirst.position(&packet), 776 + 292);
    let digest = sign(&mut packet, Scheme::KeyFirst, Side::Client);
    assert_eq!(&packet[1068..1068 + DIGEST], digest);
    assert_eq!(find(&packet, Side::Client), Some((Scheme::KeyFirst, digest)));
    assert_eq!(find(&packet, Side::Server), None, "the server's key signs otherwise");
    packet[1535] ^= 1;
    assert_eq!(find(&packet, Side::Client), None, "a byte outside the digest changed");
}

/// The published keys' digests of one input, computed with another HMAC
/// implementation (Python's `hmac` module), so that a mistyped byte of a key
/// cannot pass by signing and verifying with the same mistake.
#[test]
fn the_keys_are_the_published_ones() {
    let mut c1 = [0u8; PACKET];
    let digest = sign(&mut c1, Scheme::DigestFirst, Side::Client);
    assert_eq!(hex(&digest), CLIENT_ZERO_C1);
    let mut s1 = [0u8; PACKET];
    let digest = sign(&mut s1, Scheme::DigestFirst, Side::Server);
    assert_eq!(hex(&digest), SERVER_ZERO_S1);
    let mut c2 = [0u8; PACKET];
    sign_reply(&mut c2, Side::Client, &[1; DIGEST]);
    assert_eq!(hex(&c2[PACKET - DIGEST..]), CLIENT_REPLY);
    let mut s2 = [0u8; PACKET];
    sign_reply(&mut s2, Side::Server, &[1; DIGEST]);
    assert_eq!(hex(&s2[PACKET - DIGEST..]), SERVER_REPLY);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

const CLIENT_ZERO_C1: &str = "48568ca3c957d19edd1d11d5a3dc2205f432d23464a3dcb849a22c91822a65d0";
const SERVER_ZERO_S1: &str = "cb0601e2795f92cb6e9910805cb09d9b8050bd00faec8f9d0280024c34a90b29";
const CLIENT_REPLY: &str = "33e5bfccc391f2246de5523f306991bd229e443a5944a56f502cb657740b3699";
const SERVER_REPLY: &str = "d3589d1a4cc43f191c621f82a5c9cccd53282d0070e9f09de584a0ec47c09688";
