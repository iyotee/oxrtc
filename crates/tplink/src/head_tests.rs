#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};

use super::*;

/// Feeds its bytes to an `AsyncRead` one 1024-byte read at a time (as
/// [`read_head`] itself asks), then ends with `Ok(0)`.
struct Fixed(Vec<u8>);

impl AsyncRead for Fixed {
    fn poll_read(mut self: Pin<&mut Self>, _cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let n = self.0.len().min(buf.remaining());
        let (head, tail) = self.0.split_at(n);
        buf.put_slice(head);
        self.0 = tail.to_vec();
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn reads_a_simple_status_line_and_headers() {
    let wire =
        b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"x\"\r\nContent-Length: 0\r\n\r\n".to_vec();
    let mut stream = Fixed(wire);
    let head = read_head(&mut stream).await.unwrap();
    assert_eq!(head.status, 401);
    assert_eq!(head.header("www-authenticate"), Some("Digest realm=\"x\""));
    assert!(head.leftover.is_empty());
}

#[tokio::test]
async fn keeps_bytes_read_past_the_head_as_leftover() {
    let wire = b"HTTP/1.1 200 OK\r\nKey-Exchange: nonce=\"n\"\r\n\r\nthe body starts here".to_vec();
    let mut stream = Fixed(wire);
    let head = read_head(&mut stream).await.unwrap();
    assert_eq!(head.status, 200);
    assert_eq!(head.leftover, b"the body starts here");
}

#[tokio::test]
async fn a_head_that_never_completes_is_eof() {
    let mut stream = Fixed(b"HTTP/1.1 200 OK\r\n".to_vec());
    assert_eq!(read_head(&mut stream).await, Err(HeadError::Eof));
}

#[tokio::test]
async fn a_status_line_that_is_not_http_is_malformed() {
    let mut stream = Fixed(b"GARBAGE\r\n\r\n".to_vec());
    assert_eq!(read_head(&mut stream).await, Err(HeadError::Malformed));
}

#[tokio::test]
async fn a_head_far_over_the_bound_is_refused() {
    let mut wire = b"HTTP/1.1 200 OK\r\n".to_vec();
    wire.extend(std::iter::repeat_n(b'a', 16 * 1024));
    let mut stream = Fixed(wire);
    assert_eq!(read_head(&mut stream).await, Err(HeadError::TooLarge(MAX_HEAD_BYTES)));
}
