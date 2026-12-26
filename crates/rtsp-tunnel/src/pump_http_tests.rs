// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
use tokio::time::timeout;

use super::*;

const WAIT: Duration = Duration::from_secs(5);

async fn read_exactly(pipe: &mut DuplexStream, len: usize) -> Vec<u8> {
    let mut got = vec![0u8; len];
    timeout(WAIT, pipe.read_exact(&mut got)).await.expect("in time").expect("read");
    got
}

/// A client and a server over the two connections carry bytes both ways.
#[tokio::test]
async fn a_client_and_a_server_carry_bytes_both_ways() {
    // The GET's connection: the server writes, the client reads.
    let (get_server, get_client) = duplex(1 << 16);
    // The POST's connection: the client writes, the server reads.
    let (post_client, post_server) = duplex(1 << 16);
    let mut client = client(get_client, Vec::new(), post_client);
    let mut server = server(get_server, post_server, Vec::new());
    client.write_all(b"OPTIONS rtsp://h/x RTSP/1.0\r\nCSeq: 1\r\n\r\n").await.unwrap();
    assert_eq!(read_exactly(&mut server, 40).await, b"OPTIONS rtsp://h/x RTSP/1.0\r\nCSeq: 1\r\n\r\n");
    // A write of any length, with padding in the middle of the stream.
    for len in [1usize, 2, 3, 4, 1000] {
        client.write_all(&vec![b'x'; len]).await.unwrap();
        assert_eq!(read_exactly(&mut server, len).await, vec![b'x'; len]);
    }
    let big: Vec<u8> = (0..100_000u32).map(|i| (i % 253) as u8).collect();
    let send = big.clone();
    let writer = tokio::spawn(async move {
        server.write_all(&send).await.unwrap();
        server
    });
    assert_eq!(read_exactly(&mut client, big.len()).await, big);
    let _server = writer.await.unwrap();
}

/// What the client sends is base64 on the wire, a write at a time.
#[tokio::test]
async fn the_client_writes_base64_a_write_at_a_time() {
    let (_get_server, get_client) = duplex(1 << 16);
    let (post_client, mut post_server) = duplex(1 << 16);
    let mut client = client(get_client, Vec::new(), post_client);
    client.write_all(b"hi").await.unwrap();
    let mut raw = [0u8; 4];
    timeout(WAIT, post_server.read_exact(&mut raw)).await.unwrap().unwrap();
    assert_eq!(&raw, b"aGk=");
}

/// The bytes read with the heads are the first of each stream.
#[tokio::test]
async fn bytes_read_beyond_the_heads_are_the_first_bytes() {
    let (_get_server, get_client) = duplex(1 << 16);
    let (post_client, _post_server) = duplex(1 << 16);
    let mut client = client(get_client, b"RTSP/1.0 200 OK\r\n".to_vec(), post_client);
    assert_eq!(read_exactly(&mut client, 17).await, b"RTSP/1.0 200 OK\r\n");

    let (get_server, _get_client) = duplex(1 << 16);
    let (_post_client, post_server) = duplex(1 << 16);
    let mut server = server(get_server, post_server, b"T1BUSU9OUw==".to_vec());
    assert_eq!(read_exactly(&mut server, 7).await, b"OPTIONS");
}

/// Either connection ending ends the pipe; so does dropping it.
#[tokio::test]
async fn an_end_on_either_side_ends_the_pipe() {
    let (get_server, get_client) = duplex(1 << 16);
    let (post_client, _post_server) = duplex(1 << 16);
    let mut client = client(get_client, Vec::new(), post_client);
    drop(get_server);
    let mut rest = Vec::new();
    assert_eq!(timeout(WAIT, client.read_to_end(&mut rest)).await.unwrap().unwrap(), 0);

    let (_get_server, get_client) = duplex(1 << 16);
    let (post_client, mut post_server) = duplex(1 << 16);
    let client = super::client(get_client, Vec::new(), post_client);
    drop(client);
    let mut rest = Vec::new();
    assert_eq!(timeout(WAIT, post_server.read_to_end(&mut rest)).await.unwrap().unwrap(), 0);
}

/// Base64 that is not base64 ends the tunnel instead of feeding the RTSP side garbage.
#[tokio::test]
async fn bad_base64_ends_the_tunnel() {
    let (get_server, _get_client) = duplex(1 << 16);
    let (mut post_client, post_server) = duplex(1 << 16);
    let mut server = server(get_server, post_server, Vec::new());
    post_client.write_all(b"!!!!!!!!").await.unwrap();
    let mut rest = Vec::new();
    assert_eq!(timeout(WAIT, server.read_to_end(&mut rest)).await.unwrap().unwrap(), 0);
}
