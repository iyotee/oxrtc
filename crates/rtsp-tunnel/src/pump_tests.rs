// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
use tokio::time::timeout;

use super::*;
use crate::decoder::{Control, Decoder, Side};
use crate::frame::{Opcode, write_close, write_frame};

const WAIT: Duration = Duration::from_secs(5);

async fn read_exactly(pipe: &mut DuplexStream, len: usize) -> Vec<u8> {
    let mut got = vec![0u8; len];
    timeout(WAIT, pipe.read_exact(&mut got)).await.expect("in time").expect("read");
    got
}

/// A client and a server over one wire carry bytes both ways, in order.
#[tokio::test]
async fn a_client_and_a_server_carry_bytes_both_ways() {
    let (a, b) = duplex(1 << 16);
    let mut client = websocket(a, Vec::new(), Role::Client);
    let mut server = websocket(b, Vec::new(), Role::Server);
    client.write_all(b"OPTIONS rtsp://h/x RTSP/1.0\r\nCSeq: 1\r\n\r\n").await.unwrap();
    assert_eq!(read_exactly(&mut server, 40).await, b"OPTIONS rtsp://h/x RTSP/1.0\r\nCSeq: 1\r\n\r\n");
    let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let send = big.clone();
    let writer = tokio::spawn(async move {
        server.write_all(&send).await.unwrap();
        server
    });
    assert_eq!(read_exactly(&mut client, big.len()).await, big);
    let _server = writer.await.unwrap();
}

/// What a client writes is masked, with a key that changes from frame to frame.
#[tokio::test]
async fn a_client_masks_every_frame_with_its_own_key() {
    let (wire, mut far) = duplex(1 << 16);
    let mut client = websocket(wire, Vec::new(), Role::Client);
    for _ in 0..3 {
        client.write_all(b"abcdefgh").await.unwrap();
        // Let each write become a frame of its own.
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut raw = vec![0u8; 3 * (2 + 4 + 8)];
    timeout(WAIT, far.read_exact(&mut raw)).await.unwrap().unwrap();
    let mut keys = Vec::new();
    for frame in raw.chunks(14) {
        assert_eq!(frame[0], 0x82, "a final binary frame");
        assert_eq!(frame[1], 0x80 | 8, "masked, 8 bytes");
        keys.push(frame[2..6].to_vec());
        let plain: Vec<u8> = frame[6..].iter().zip(frame[2..6].iter().cycle()).map(|(b, k)| b ^ k).collect();
        assert_eq!(plain, b"abcdefgh");
    }
    keys.sort();
    keys.dedup();
    assert!(keys.len() > 1, "the same masking key for every frame: {keys:?}");
}

/// A server's frames are not masked, and a masked frame to a client is a protocol error.
#[tokio::test]
async fn a_server_does_not_mask_and_a_client_refuses_a_masked_frame() {
    let (wire, mut far) = duplex(1 << 16);
    let mut server = websocket(wire, Vec::new(), Role::Server);
    // The server reads masked frames from the far end and writes plain ones.
    let mut out = Vec::new();
    write_frame(&mut out, Opcode::Binary, true, b"ping?", Some([1, 2, 3, 4]));
    far.write_all(&out).await.unwrap();
    assert_eq!(read_exactly(&mut server, 5).await, b"ping?");
    server.write_all(b"hello").await.unwrap();
    let mut raw = [0u8; 7];
    timeout(WAIT, far.read_exact(&mut raw)).await.unwrap().unwrap();
    assert_eq!(raw, [0x82, 5, b'h', b'e', b'l', b'l', b'o']);

    let (wire, mut far) = duplex(1 << 16);
    let mut client = websocket(wire, Vec::new(), Role::Client);
    let mut out = Vec::new();
    write_frame(&mut out, Opcode::Binary, true, b"x", Some([9, 9, 9, 9]));
    far.write_all(&out).await.unwrap();
    // The client answers with a close frame, code 1002, and ends the pipe.
    let mut answer = Vec::new();
    timeout(WAIT, far.read_to_end(&mut answer)).await.unwrap().unwrap();
    let (mut data, mut controls) = (Vec::new(), Vec::new());
    Decoder::new(Side::Server).decode(&answer, &mut data, &mut controls).unwrap();
    assert_eq!(controls, [Control::Close(Some(1002))]);
    let mut rest = Vec::new();
    assert_eq!(timeout(WAIT, client.read_to_end(&mut rest)).await.unwrap().unwrap(), 0);
}

/// A close frame ends the pipe once what came before it has been read, and is answered.
#[tokio::test]
async fn a_close_frame_ends_the_pipe_after_the_data_before_it() {
    let (wire, mut far) = duplex(1 << 16);
    let mut client = websocket(wire, Vec::new(), Role::Client);
    let mut out = Vec::new();
    write_frame(&mut out, Opcode::Binary, true, b"last words", None);
    write_close(&mut out, 1000, None);
    far.write_all(&out).await.unwrap();
    let mut got = Vec::new();
    timeout(WAIT, client.read_to_end(&mut got)).await.unwrap().unwrap();
    assert_eq!(got, b"last words");
    let mut answer = Vec::new();
    timeout(WAIT, far.read_to_end(&mut answer)).await.unwrap().unwrap();
    let (mut data, mut controls) = (Vec::new(), Vec::new());
    Decoder::new(Side::Server).decode(&answer, &mut data, &mut controls).unwrap();
    assert_eq!(controls, [Control::Close(Some(1000))]);
}

/// Dropping the pipe closes the connection politely.
#[tokio::test]
async fn dropping_the_pipe_sends_a_close_and_ends_the_connection() {
    let (wire, mut far) = duplex(1 << 16);
    let client = websocket(wire, Vec::new(), Role::Client);
    drop(client);
    let mut answer = Vec::new();
    timeout(WAIT, far.read_to_end(&mut answer)).await.unwrap().unwrap();
    let (mut data, mut controls) = (Vec::new(), Vec::new());
    Decoder::new(Side::Server).decode(&answer, &mut data, &mut controls).unwrap();
    assert_eq!(controls, [Control::Close(Some(1000))]);
}

/// A ping is answered with its own payload; a flood of them is answered once or a few times, never once each.
#[tokio::test]
async fn a_flood_of_pings_costs_a_few_pongs() {
    let (wire, mut far) = duplex(1 << 20);
    let mut client = websocket(wire, Vec::new(), Role::Client);
    let mut out = Vec::new();
    for i in 0..2000u32 {
        write_frame(&mut out, Opcode::Ping, true, &i.to_be_bytes(), None);
    }
    write_frame(&mut out, Opcode::Binary, true, b"!", None);
    far.write_all(&out).await.unwrap();
    assert_eq!(read_exactly(&mut client, 1).await, b"!");
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(client);
    let mut answer = Vec::new();
    timeout(WAIT, far.read_to_end(&mut answer)).await.unwrap().unwrap();
    let (mut data, mut controls) = (Vec::new(), Vec::new());
    Decoder::new(Side::Server).decode(&answer, &mut data, &mut controls).unwrap();
    let pongs = controls.iter().filter(|c| matches!(c, Control::Pong)).count();
    assert!((1..=50).contains(&pongs), "{pongs} pongs for 2000 pings");
}

/// A quiet line is pinged, so that an idle connection is not forgotten on the way.
#[tokio::test]
async fn a_quiet_line_is_pinged() {
    let (wire, mut far) = duplex(1 << 16);
    let _client = websocket_pinging(wire, Vec::new(), Role::Client, Duration::from_millis(30));
    let mut raw = [0u8; 6];
    timeout(WAIT, far.read_exact(&mut raw)).await.unwrap().unwrap();
    assert_eq!(raw[0], 0x89, "a final ping");
    assert_eq!(raw[1], 0x80, "masked, empty");
}

/// The bytes read with the head are the first frames.
#[tokio::test]
async fn bytes_read_beyond_the_head_are_the_first_frames() {
    let mut first = Vec::new();
    write_frame(&mut first, Opcode::Binary, true, b"RTSP/1.0 200 OK\r\n\r\n", None);
    let (head, tail) = first.split_at(5);
    let (wire, mut far) = duplex(1 << 16);
    let mut client = websocket(wire, head.to_vec(), Role::Client);
    // The rest of the frame arrives on the wire later.
    far.write_all(tail).await.unwrap();
    assert_eq!(read_exactly(&mut client, 19).await, b"RTSP/1.0 200 OK\r\n\r\n");
}
