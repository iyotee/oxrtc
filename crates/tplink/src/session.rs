//! Dials a Tapo or Vigi camera's `/stream` endpoint, authenticates with
//! Digest, reads its Key-Exchange header and derives the AES-128-CBC key
//! and IV, then lets a caller open the preview stream and read its
//! decrypted parts. One raw TCP connection, HTTP/1.1 written and read by
//! hand (`oxrtc_net::connect`; hyper is not on this crate's graph), as
//! go2rtc's `pkg/tapo/client.go` does.

use http_auth::{PasswordClient, PasswordParams};
use md5::{Digest as _, Md5};
use oxrtc_core::SourceError;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::aes_cbc::{self, BLOCK};
use crate::config::{SessionConfig, Subtype};
use crate::digest;
use crate::head::{self, HeadError, ResponseHead};
use crate::multipart::{Part, PartsReader};
use crate::request;

/// Longest a challenge's own error body may be, drained and discarded
/// before the authenticated request follows it on the same connection
/// (go2rtc's `io.Copy(io.Discard, res.Body)`).
const MAX_DRAINED_BODY: usize = 64 * 1024;

/// An authenticated Tapo or Vigi connection, before the preview stream is
/// asked for ([`Session::start_preview`]).
pub struct Session {
    stream: TcpStream,
    reader: PartsReader,
    key: [u8; BLOCK],
    iv: [u8; BLOCK],
    channel: u8,
    subtype: Subtype,
}

/// Dials `config.host`, authenticates and exchanges keys.
pub async fn open(config: &SessionConfig) -> Result<Session, SourceError> {
    let mut stream =
        oxrtc_net::connect(&config.host, config.port, config.timeout).await.map_err(SourceError::Unreachable)?;
    let path = request_path(config);

    send_request(&mut stream, &config.host, &path, None).await?;
    let challenge = read_response_head(&mut stream, config.timeout).await?;
    if challenge.status != 401 {
        return Err(status_error(challenge.status, "expected a Digest challenge"));
    }
    drain_body(&mut stream, &challenge).await?;
    let www_authenticate = challenge.header("www-authenticate").unwrap_or_default().to_owned();
    let sha256 = www_authenticate.contains("encrypt_type=\"3\"");
    let (auth_user, auth_pass) = digest::auth_credentials(config.brand, &config.username, &config.password, sha256);
    let authorization = authorization_header(&www_authenticate, &auth_user, &auth_pass, &path)?;

    send_request(&mut stream, &config.host, &path, Some(&authorization)).await?;
    let answer = read_response_head(&mut stream, config.timeout).await?;
    if answer.status != 200 {
        return Err(status_error(answer.status, "the camera refused the session"));
    }

    let key_exchange = answer.header("key-exchange").unwrap_or_default().to_owned();
    let nonce2 = between(&key_exchange, "nonce=\"", "\"").unwrap_or_default();
    let key_exchange_username = between(&key_exchange, "username=\"", "\"");
    if key_exchange_username.as_deref() == Some(digest::UNPROVISIONED_USERNAME) {
        tracing::warn!("a camera that was never provisioned (CVE-2022-37255): using its default key");
    }
    let sha256_key = key_exchange.contains("encrypt_type=\"3\"");
    let (key_user, key_pass) = digest::key_credentials(
        config.brand,
        &config.username,
        &config.password,
        sha256_key,
        key_exchange_username.as_deref(),
    );
    let key = md5_bytes(&format!("{nonce2}:{key_pass}"));
    let iv = md5_bytes(&format!("{key_user}:{nonce2}"));

    let mut reader = PartsReader::new("device-stream-boundary--");
    if !answer.leftover.is_empty() {
        reader.feed(&answer.leftover).map_err(|error| SourceError::Protocol(error.to_string()))?;
    }
    Ok(Session { stream, reader, key, iv, channel: config.channel, subtype: config.subtype })
}

impl Session {
    /// Asks the camera for the preview stream and returns its `session_id`:
    /// go2rtc's `SetupStream`, sent only once the connection is open.
    pub async fn start_preview(&mut self) -> Result<String, SourceError> {
        let body = request::preview_request_body(self.channel, self.subtype);
        let framed = request::frame_client_part("application/json", &body);
        self.stream.write_all(&framed).await.map_err(|error| SourceError::Unreachable(error.to_string()))?;
        loop {
            let part = self.read_raw_part().await?;
            if part.header("content-type") == Some("application/json") {
                return request::session_id(&part.body)
                    .ok_or_else(|| SourceError::Protocol("a session answer with no session_id".into()));
            }
        }
    }

    /// The next media part, decrypted: `video/mp2t` MPEG-TS bytes, the
    /// camera's audio types included. Non-media parts (none expected once
    /// the preview is open, but a camera is not trusted on that) are
    /// skipped.
    pub async fn read_part(&mut self) -> Result<Vec<u8>, SourceError> {
        loop {
            let part = self.read_raw_part().await?;
            if part.header("content-type") != Some("video/mp2t") {
                continue;
            }
            let mut body = part.body;
            let plain_len = aes_cbc::decrypt_cbc(&self.key, &self.iv, &mut body)
                .map_err(|error| SourceError::Protocol(error.to_string()))?
                .len();
            body.truncate(plain_len);
            return Ok(body);
        }
    }

    async fn read_raw_part(&mut self) -> Result<Part, SourceError> {
        loop {
            if let Some(part) = self.reader.next_part() {
                return Ok(part);
            }
            let mut chunk = [0u8; 4096];
            let read =
                self.stream.read(&mut chunk).await.map_err(|error| SourceError::Unreachable(error.to_string()))?;
            if read == 0 {
                return Err(SourceError::Unreachable("the camera closed the connection".into()));
            }
            self.reader
                .feed(chunk.get(..read).unwrap_or(&[]))
                .map_err(|error| SourceError::Protocol(error.to_string()))?;
        }
    }
}

/// `/stream`, with `?deviceId=` when the config names one.
fn request_path(config: &SessionConfig) -> String {
    match &config.device_id {
        Some(id) => format!("/stream?deviceId={id}"),
        None => "/stream".to_owned(),
    }
}

/// Writes the `POST <path>` request this crate sends, with or without its
/// `Authorization` answer to a previous challenge.
async fn send_request(
    stream: &mut TcpStream,
    host: &str,
    path: &str,
    authorization: Option<&str>,
) -> Result<(), SourceError> {
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\n\
         Content-Type: multipart/mixed; boundary=--client-stream-boundary--\r\nContent-Length: 0\r\n"
    );
    if let Some(value) = authorization {
        head.push_str("Authorization: ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.map_err(|error| SourceError::Unreachable(error.to_string()))
}

async fn read_response_head(stream: &mut TcpStream, total: std::time::Duration) -> Result<ResponseHead, SourceError> {
    match timeout(total, head::read_head(stream)).await {
        Ok(result) => result.map_err(head_to_source_error),
        Err(_) => Err(SourceError::Unreachable(format!("no response head within {}s", total.as_secs()))),
    }
}

fn head_to_source_error(error: HeadError) -> SourceError {
    match error {
        HeadError::Eof => SourceError::Unreachable("the camera closed the connection".into()),
        other => SourceError::Protocol(other.to_string()),
    }
}

fn status_error(status: u16, context: &str) -> SourceError {
    match status {
        401 => SourceError::Auth,
        400 | 404 => SourceError::Declined(format!("{status} {context}")),
        403 | 429 | 500..=599 => SourceError::Busy(format!("{status} {context}")),
        _ => SourceError::Protocol(format!("{status} {context}")),
    }
}

/// Reads and discards a challenge's own body, if it declared one past what
/// [`head::read_head`] already buffered as leftover: a 401 this specific
/// endpoint is not known to send a body for, but go2rtc drains it anyway.
async fn drain_body(stream: &mut TcpStream, head: &ResponseHead) -> Result<(), SourceError> {
    let length: usize = head.header("content-length").and_then(|value| value.parse().ok()).unwrap_or(0);
    if length > MAX_DRAINED_BODY {
        return Err(SourceError::Protocol("a challenge response body over the drain bound".into()));
    }
    let mut remaining = length.saturating_sub(head.leftover.len());
    let mut scratch = [0u8; 4096];
    while remaining > 0 {
        let want = remaining.min(scratch.len());
        let target = scratch.get_mut(..want).unwrap_or(&mut []);
        let read = stream.read(target).await.map_err(|error| SourceError::Unreachable(error.to_string()))?;
        if read == 0 {
            return Err(SourceError::Unreachable("the camera closed the connection".into()));
        }
        remaining -= read;
    }
    Ok(())
}

/// The `Authorization` header value answering `www_authenticate` as
/// `auth_user`/`auth_pass`, for `POST path`, no body.
fn authorization_header(
    www_authenticate: &str,
    auth_user: &str,
    auth_pass: &str,
    path: &str,
) -> Result<String, SourceError> {
    let mut client = PasswordClient::builder()
        .challenges(www_authenticate)
        .build()
        .map_err(|_| SourceError::Protocol("a challenge this client cannot answer".into()))?;
    let params =
        PasswordParams { username: auth_user, password: auth_pass, uri: path, method: "POST", body: Some(&[]) };
    client.respond(&params).map_err(|_| SourceError::Auth)
}

/// The text between the first `prefix` and the next `suffix` after it
/// (go2rtc's `core.Between`): used for the Key-Exchange header's own
/// parameters, which `http_auth` has no reason to parse.
fn between(text: &str, prefix: &str, suffix: &str) -> Option<String> {
    let after_prefix = text.find(prefix).map(|at| at + prefix.len())?;
    let rest = text.get(after_prefix..)?;
    let end = rest.find(suffix)?;
    rest.get(..end).map(ToOwned::to_owned)
}

fn md5_bytes(input: &str) -> [u8; BLOCK] {
    let digest = Md5::digest(input.as_bytes());
    let mut out = [0u8; BLOCK];
    out.copy_from_slice(digest.as_ref());
    out
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
