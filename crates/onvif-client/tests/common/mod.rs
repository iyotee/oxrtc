//! A scripted ONVIF device on `127.0.0.1:0`, for the transport tests
//! (`OVB1`): reads one SOAP `POST` (head and body) at a time and answers
//! with whatever the handler returns.
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub mod digest;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// One SOAP request the device received.
#[derive(Debug, Clone)]
pub struct Req {
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub connection: usize,
}

impl Req {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// What the device does with a request.
pub enum Reply {
    /// Writes the bytes and keeps the connection for the next request.
    Raw(Vec<u8>),
    /// Writes the head, then `extra_mib` mebibytes of filler, with no
    /// `Content-Length` (closes to end the body): an answer meant to run
    /// past [`oxrtc_onvif_client::MAX_BODY_BYTES`].
    Oversized { head: Vec<u8>, extra_mib: usize },
    /// Writes nothing and never answers, until the peer gives up.
    Hangs,
    /// Writes the head and closes without a body: an `HTTP/1.0` answer with
    /// no length, ended by the socket closing.
    CloseDelimited(Vec<u8>),
}

type Handler = Arc<dyn Fn(&Req) -> Reply + Send + Sync>;

pub struct Server {
    pub port: u16,
    pub requests: Arc<Mutex<Vec<Req>>>,
    pub connections: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    pub async fn start(handler: impl Fn(&Req) -> Reply + Send + Sync + 'static) -> Self {
        Self::start_on("127.0.0.1:0", handler).await.unwrap()
    }

    /// The same device on another address (`[::1]:0` for an IPv6 literal);
    /// `None` when the host cannot bind it.
    pub async fn start_on(bind: &str, handler: impl Fn(&Req) -> Reply + Send + Sync + 'static) -> Option<Self> {
        let listener = TcpListener::bind(bind).await.ok()?;
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let handler: Handler = Arc::new(handler);
        let (log, count) = (requests.clone(), connections.clone());
        let task = tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else { return };
                let (handler, log) = (handler.clone(), log.clone());
                let connection = count.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(talk(socket, handler, log, connection));
            }
        });
        Some(Self { port, requests, connections, task })
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn requests(&self) -> Vec<Req> {
        self.requests.lock().unwrap().clone()
    }
}

async fn talk<I: AsyncRead + AsyncWrite + Unpin>(
    mut io: I,
    handler: Handler,
    log: Arc<Mutex<Vec<Req>>>,
    connection: usize,
) {
    let mut buf = Vec::new();
    loop {
        let end = loop {
            if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            let mut chunk = [0u8; 4096];
            match io.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        };
        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
        buf.drain(..end);
        let mut lines = head.lines();
        let Some(path) = lines.next().and_then(|l| l.split(' ').nth(1)).map(str::to_owned) else { return };
        let headers: Vec<(String, String)> =
            lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect();
        let content_length = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        while buf.len() < content_length {
            let mut chunk = [0u8; 4096];
            match io.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        let body = buf[..content_length].to_vec();
        buf.drain(..content_length);
        let request = Req { path, headers, body, connection };
        log.lock().unwrap().push(request.clone());
        match handler(&request) {
            Reply::Raw(bytes) => {
                if io.write_all(&bytes).await.is_err() {
                    return;
                }
            }
            Reply::Oversized { head, extra_mib } => {
                if io.write_all(&head).await.is_err() {
                    return;
                }
                let filler = vec![b'x'; 1024 * 1024];
                for _ in 0..extra_mib + 1 {
                    if io.write_all(&filler).await.is_err() {
                        return;
                    }
                }
                let _ = io.shutdown().await;
                return;
            }
            Reply::Hangs => {
                std::future::pending::<()>().await;
            }
            Reply::CloseDelimited(bytes) => {
                let _ = io.write_all(&bytes).await;
                let _ = io.flush().await;
                let _ = io.shutdown().await;
                return;
            }
        }
    }
}

/// `HTTP/1.1 200` with a `Content-Length` body.
pub fn ok(body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/soap+xml; charset=utf-8\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body);
    out
}

/// `HTTP/1.1 200`, chunked.
pub fn chunked(parts: &[&[u8]]) -> Vec<u8> {
    let mut out =
        b"HTTP/1.1 200 OK\r\nContent-Type: application/soap+xml; charset=utf-8\r\nTransfer-Encoding: chunked\r\n\r\n"
            .to_vec();
    for part in parts {
        out.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
        out.extend_from_slice(part);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"0\r\n\r\n");
    out
}

/// `HTTP/1.0 200`, no length: the body ends when the connection closes.
pub fn http10_close_delimited(body: &[u8]) -> Vec<u8> {
    let mut out = b"HTTP/1.0 200 OK\r\nContent-Type: application/soap+xml; charset=utf-8\r\n\r\n".to_vec();
    out.extend_from_slice(body);
    out
}

pub fn status(code: u16, headers: &[&str]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {code} X\r\n");
    for h in headers {
        out.push_str(h);
        out.push_str("\r\n");
    }
    out.push_str("Content-Length: 0\r\n\r\n");
    out.into_bytes()
}
