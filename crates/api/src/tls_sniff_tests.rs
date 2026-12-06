use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

#[test]
fn a_tls_record_is_tls() {
    assert_eq!(classify(&[0x16, 0x03, 0x01]), Verdict::Tls);
    assert_eq!(classify(&[0x16]), Verdict::Tls);
}

#[test]
fn nothing_yet_is_more() {
    assert_eq!(classify(b""), Verdict::More);
}

#[test]
fn every_method_followed_by_a_space_is_http() {
    for method in ["GET ", "HEAD ", "POST ", "PUT ", "DELETE ", "OPTIONS ", "PATCH ", "CONNECT ", "TRACE "] {
        assert_eq!(classify(format!("{method}/ HTTP/1.1").as_bytes()), Verdict::Http, "{method}");
    }
}

#[test]
fn a_start_of_a_method_waits_for_the_rest() {
    assert_eq!(classify(b"G"), Verdict::More);
    assert_eq!(classify(b"GET"), Verdict::More);
    assert_eq!(classify(b"OPTION"), Verdict::More);
    assert_eq!(classify(b"PO"), Verdict::More);
}

#[test]
fn bytes_that_are_no_method_go_to_the_handshake() {
    assert_eq!(classify(b"GOT /"), Verdict::Tls);
    assert_eq!(classify(b"\x00\x01\x02"), Verdict::Tls);
    assert_eq!(classify(b"SSH-2.0"), Verdict::Tls);
    assert_eq!(classify(b"GETX /"), Verdict::Tls);
    // A method's last byte before its space still waits; one more byte that is no space does not.
    assert_eq!(classify(b"OPTIONS"), Verdict::More);
    assert_eq!(classify(b"OPTIONSX"), Verdict::Tls);
}

#[tokio::test]
async fn a_rewound_stream_reads_the_prefix_then_the_rest() {
    let (mut client, server) = tokio::io::duplex(64);
    client.write_all(b"world").await.unwrap();
    client.shutdown().await.unwrap();
    let mut rewound = Rewind::new(b"hello ".to_vec(), server);
    let mut all = Vec::new();
    rewound.read_to_end(&mut all).await.unwrap();
    assert_eq!(all, b"hello world");
}

#[tokio::test]
async fn a_prefix_longer_than_the_reader_s_buffer_is_read_in_pieces() {
    let (_client, server) = tokio::io::duplex(64);
    let mut rewound = Rewind::new(b"abcdefgh".to_vec(), server);
    let mut two = [0u8; 2];
    let mut got = Vec::new();
    for _ in 0..4 {
        rewound.read_exact(&mut two).await.unwrap();
        got.extend_from_slice(&two);
    }
    assert_eq!(got, b"abcdefgh");
}

#[test]
fn the_answer_says_what_its_length_is() {
    let text = std::str::from_utf8(PLAIN_HTTP_ANSWER).unwrap();
    let (_, body) = text.split_once("\r\n\r\n").unwrap();
    assert_eq!(body.len(), 48);
    assert!(text.contains("Content-Length: 48"));
}
