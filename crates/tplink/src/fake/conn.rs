//! One connection of the fake camera: the 401 challenge, the authenticated
//! 200 with its `Key-Exchange` header, the client's JSON request, the
//! JSON answer and the encrypted media parts. The wire is the one go2rtc
//! 1.9.15's `pkg/tapo` client speaks (the oracle test runs that client
//! against this); the multipart framing is Go's own: a part is
//! `\r\n` + `--` + the boundary parameter (which itself starts with `--`,
//! hence four dashes) + headers + body.

use std::io;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use md5::{Digest as _, Md5};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::{Shared, auth};
use crate::aes_cbc::{BLOCK, encrypt_blocks};
use crate::digest::{UNPROVISIONED_PASSWORD, UNPROVISIONED_USERNAME};
use crate::headers;

/// Longest request head or client part this fake reads.
const MAX_BYTES: usize = 64 * 1024;

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

/// A connection and the bytes read from it and not yet used.
struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl Conn {
    /// Reads until `buf` holds `pattern`; returns the offset it starts at.
    async fn fill_until(&mut self, pattern: &[u8]) -> io::Result<usize> {
        loop {
            if let Some(at) = headers::find_subslice(&self.buf, pattern) {
                return Ok(at);
            }
            if self.buf.len() > MAX_BYTES {
                return Err(invalid("a head over the bound"));
            }
            let mut chunk = [0u8; 2048];
            let read = self.stream.read(&mut chunk).await?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.buf.extend_from_slice(chunk.get(..read).unwrap_or(&[]));
        }
    }

    /// Reads until `buf` holds at least `len` bytes.
    async fn fill_to(&mut self, len: usize) -> io::Result<()> {
        while self.buf.len() < len {
            let mut chunk = [0u8; 2048];
            let read = self.stream.read(&mut chunk).await?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.buf.extend_from_slice(chunk.get(..read).unwrap_or(&[]));
        }
        Ok(())
    }

    fn take(&mut self, len: usize) -> Vec<u8> {
        let rest = self.buf.split_off(len.min(self.buf.len()));
        std::mem::replace(&mut self.buf, rest)
    }

    /// One request head: the request line and the lowercase-named headers.
    async fn request_head(&mut self) -> io::Result<(String, Vec<(String, String)>)> {
        let end = self.fill_until(b"\r\n\r\n").await?;
        let head = self.take(end + 4);
        let text = String::from_utf8_lossy(head.get(..end).unwrap_or(&[])).into_owned();
        let (line, rest) = text.split_once("\r\n").unwrap_or((text.as_str(), ""));
        let parsed = headers::parse(rest.as_bytes(), 32).map_err(|_| invalid("a malformed header"))?;
        Ok((line.to_owned(), parsed))
    }

    /// The body of the client's next multipart part (after its delimiter and
    /// header block), its `Content-Length` bytes.
    async fn client_part(&mut self) -> io::Result<Vec<u8>> {
        let delimiter_at = self.fill_until(b"--client-stream-boundary--").await?;
        self.take(delimiter_at);
        let blank = self.fill_until(b"\r\n\r\n").await?;
        let block = self.take(blank + 4);
        let text = String::from_utf8_lossy(block.get(..blank).unwrap_or(&[])).into_owned();
        let after_line = text.split_once("\r\n").map_or("", |(_, rest)| rest);
        let parsed = headers::parse(after_line.as_bytes(), 16).map_err(|_| invalid("a malformed part header"))?;
        let length: usize = headers::get(&parsed, "content-length")
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| invalid("no length"))?;
        if length > MAX_BYTES {
            return Err(invalid("a part over the bound"));
        }
        self.fill_to(length).await?;
        Ok(self.take(length))
    }

    async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes).await
    }

    /// One device part: `Content-Type`, `Content-Length` and the body.
    async fn write_part(&mut self, content_type: &str, body: &[u8]) -> io::Result<()> {
        let mut out = format!(
            "\r\n----device-stream-boundary--\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        self.write(&out).await
    }
}

fn md5_block(text: &str) -> [u8; BLOCK] {
    let mut out = [0u8; BLOCK];
    out.copy_from_slice(Md5::digest(text.as_bytes()).as_ref());
    out
}

/// Serves `stream` until it closes or the session ends.
pub(super) async fn serve(stream: TcpStream, shared: Arc<Shared>) {
    shared.stats.connections.fetch_add(1, Ordering::SeqCst);
    let mut conn = Conn { stream, buf: Vec::new() };
    let _ = run(&mut conn, &shared).await;
}

async fn run(conn: &mut Conn, shared: &Shared) -> io::Result<()> {
    let config = &shared.config;
    let seed = shared.stats.connections.load(Ordering::SeqCst);
    let nonce = auth::md5_hex(&format!("nonce:{seed}:{:?}", std::time::SystemTime::now()));
    let opaque = auth::md5_hex(&format!("opaque:{nonce}"));
    loop {
        let (line, request) = conn.request_head().await?;
        let mut words = line.split(' ');
        let (method, target) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
        if method != "POST" || !(target == "/stream" || target.starts_with("/stream?")) {
            conn.write(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n").await?;
            return Ok(());
        }
        let Some(authorization) = headers::get(&request, "authorization") else {
            shared.stats.challenges.fetch_add(1, Ordering::SeqCst);
            let challenge = auth::challenge(&nonce, &opaque, config.sha256);
            let response =
                format!("HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: {challenge}\r\nContent-Length: 0\r\n\r\n");
            conn.write(response.as_bytes()).await?;
            continue;
        };
        if !auth::verify(authorization, &nonce, target, &config.digest_user, &config.digest_password) {
            shared.stats.rejected.fetch_add(1, Ordering::SeqCst);
            conn.write(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n").await?;
            return Ok(());
        }
        shared.stats.sessions.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut targets) = shared.stats.targets.lock() {
            targets.push(target.to_owned());
        }
        break;
    }

    let key_nonce = auth::md5_hex(&format!("key:{nonce}"));
    let mut exchange = format!("nonce=\"{key_nonce}\"");
    if config.sha256 {
        exchange.push_str(", encrypt_type=\"3\"");
    }
    let (key_user, key_password) = if config.unprovisioned {
        exchange.push_str(&format!(", username=\"{UNPROVISIONED_USERNAME}\""));
        (UNPROVISIONED_USERNAME, UNPROVISIONED_PASSWORD)
    } else {
        (config.key_user.as_str(), config.key_password.as_str())
    };
    let key = md5_block(&format!("{key_nonce}:{key_password}"));
    let iv = md5_block(&format!("{key_user}:{key_nonce}"));
    let ok = format!(
        "HTTP/1.1 200 OK\r\nKey-Exchange: {exchange}\r\n\
         Content-Type: multipart/mixed; boundary=--device-stream-boundary--\r\n\r\n"
    );
    conn.write(ok.as_bytes()).await?;

    let body = conn.client_part().await?;
    if let Ok(mut requests) = shared.stats.requests.lock() {
        requests.push(String::from_utf8_lossy(&body).into_owned());
    }
    let answer =
        format!("{{\"type\":\"response\",\"seq\":1,\"params\":{{\"session_id\":\"fake-{seed}\"}},\"error_code\":0}}");
    conn.write_part("application/json", answer.as_bytes()).await?;
    stream_media(conn, shared, &key, &iv).await
}

/// The canned MPEG-TS, `part_size` bytes at a time, each part encrypted
/// under the exchange's key and a restored IV, one every `part_interval`.
async fn stream_media(conn: &mut Conn, shared: &Shared, key: &[u8; BLOCK], iv: &[u8; BLOCK]) -> io::Result<()> {
    let config = &shared.config;
    let mut sent = 0usize;
    loop {
        for chunk in config.media.chunks(config.part_size.max(1)) {
            if config.drop_after_parts == Some(sent) {
                return Ok(());
            }
            let mut padded = chunk.to_vec();
            let pad = BLOCK - chunk.len() % BLOCK;
            let pad_byte = match config.bad_pad {
                Some((part, byte)) if part == sent => byte,
                _ => u8::try_from(pad).unwrap_or(1),
            };
            padded.resize(chunk.len() + pad, pad_byte);
            encrypt_blocks(key, iv, &mut padded);
            conn.write_part("video/mp2t", &padded).await?;
            sent += 1;
            shared.stats.parts.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(config.part_interval).await;
        }
        if !config.repeat || config.media.is_empty() {
            // The media is over: a camera keeps the connection open.
            std::future::pending::<()>().await;
        }
    }
}
