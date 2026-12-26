//! Raw HTTP reads of the byte routes (`stream.aac`, `stream.ts`, ...): one reader over a
//! socket whose chunked body is un-chunked, and the wait before the first byte, as a
//! player sees them. The credential is the one the tests' configurations set.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const USER: &str = "admin";
pub const PASS: &str = "s3cret-api";

/// One reader over a raw socket: its request, the response head and the
/// chunked body's bytes for `seconds` or until the server ends it; the API's
/// credential sent when `credential` (go2rtc's API wants none).
pub async fn read_chunked(addr: SocketAddr, path: String, seconds: u64, credential: bool) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let auth = if credential {
        format!("Authorization: Basic {}\r\n", base64_of(&format!("{USER}:{PASS}")))
    } else {
        String::new()
    };
    let request = format!("GET {path} HTTP/1.1\r\nHost: x\r\n{auth}\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
    let mut buffer = [0u8; 8192];
    while let Ok(Ok(n)) = tokio::time::timeout_at(deadline, stream.read(&mut buffer)).await {
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..n]);
    }
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("a response head") + 4;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    // Un-chunk what came (the last chunk may be cut by the deadline).
    let mut body = Vec::new();
    let mut rest = &raw[split..];
    while let Some(end) = rest.windows(2).position(|w| w == b"\r\n") {
        let size = usize::from_str_radix(std::str::from_utf8(&rest[..end]).unwrap().trim(), 16).unwrap();
        if size == 0 || rest.len() < end + 2 + size + 2 {
            break;
        }
        body.extend_from_slice(&rest[end + 2..end + 2 + size]);
        rest = &rest[end + 2 + size + 2..];
    }
    (head, body)
}

/// Time from the request to the first byte of the body (and to the head), on
/// a fresh connection: what a player waits before its first sound.
pub async fn first_byte(addr: SocketAddr, path: &str, credential: bool) -> (Duration, Duration) {
    let started = Instant::now();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let auth = if credential {
        format!("Authorization: Basic {}\r\n", base64_of(&format!("{USER}:{PASS}")))
    } else {
        String::new()
    };
    stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n{auth}\r\n").as_bytes()).await.unwrap();
    let (mut raw, mut head_at) = (Vec::new(), None);
    let mut buffer = [0u8; 8192];
    let limit = Duration::from_secs(10);
    while started.elapsed() < limit {
        let Ok(Ok(n)) = tokio::time::timeout(limit, stream.read(&mut buffer)).await else { break };
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buffer[..n]);
        if head_at.is_none() && raw.windows(4).any(|w| w == b"\r\n\r\n") {
            head_at = Some(started.elapsed());
        }
        if let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n")
            && raw.len() > split + 4 + 16
        {
            return (head_at.unwrap_or_default(), started.elapsed());
        }
    }
    (head_at.unwrap_or_default(), started.elapsed())
}

pub fn base64_of(text: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = text.as_bytes();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}
