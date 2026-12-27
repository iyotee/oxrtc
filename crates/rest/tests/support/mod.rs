//! A scripted HTTPS server on a real socket, with a self-signed certificate
//! of its own: the vendor cloud of the proof tests. One request per
//! connection (`Connection: close`), answered by a closure that sees what the
//! client sent.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing, dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oxrtc_net::ServerTls;
use oxrtc_net::testing::{Identity, identity};
use oxrtc_rest::{Client, ClientConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// What the client sent.
#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub path: String,
    /// Header names lower-cased.
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// What the server answers.
pub enum Reply {
    /// A complete answer.
    Full { status: u16, headers: Vec<(String, String)>, body: Vec<u8> },
    /// The head of an answer promising `promised` body bytes, `sent` of them
    /// sent, then silence for `silence`.
    Stall { sent: usize, promised: usize, silence: Duration },
    /// Nothing at all for `Duration` (the head is not sent).
    Silent(Duration),
}

pub fn ok(body: &str) -> Reply {
    Reply::Full { status: 200, headers: Vec::new(), body: body.as_bytes().to_vec() }
}

pub fn redirect(to: &str) -> Reply {
    Reply::Full { status: 302, headers: vec![("Location".into(), to.into())], body: Vec::new() }
}

pub fn with_header(status: u16, name: &str, value: &str) -> Reply {
    Reply::Full { status, headers: vec![(name.into(), value.into())], body: Vec::new() }
}

pub type Handler = dyn Fn(&Seen) -> Reply + Send + Sync + 'static;

/// A running server: its address, every request it saw, and its task.
pub struct Fake {
    pub addr: SocketAddr,
    pub seen: Arc<Mutex<Vec<Seen>>>,
    task: JoinHandle<()>,
}

impl Fake {
    pub fn url(&self, path: &str) -> String {
        format!("https://127.0.0.1:{}{path}", self.addr.port())
    }

    pub fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The certificate every fake of a test shares.
pub fn cert() -> Identity {
    identity(&["127.0.0.1"])
}

/// A client that trusts `id` besides the system's roots.
pub fn client_for(id: &Identity, tweak: impl FnOnce(&mut ClientConfig)) -> Client {
    let mut config = ClientConfig { extra_roots: vec![id.cert_der.clone()], ..ClientConfig::default() };
    tweak(&mut config);
    Client::new(config)
}

/// Serves `handler` over TLS on a port the system picks.
pub async fn serve(id: &Identity, handler: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> Fake {
    let tls = ServerTls::from_pem(id.cert_pem.as_bytes(), id.key_pem.as_bytes(), &["http/1.1"]).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let handler: Arc<Handler> = Arc::new(handler);
    let log = seen.clone();
    let task = tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let (acceptor, handler, log) = (tls.acceptor(), handler.clone(), log.clone());
            tokio::spawn(async move {
                let Ok(mut stream) = acceptor.accept(tcp).await else { return };
                let Some(seen) = read_request(&mut stream).await else { return };
                log.lock().unwrap().push(seen.clone());
                write_reply(&mut stream, handler(&seen)).await;
            });
        }
    });
    Fake { addr, seen, task }
}

async fn read_request<S: AsyncReadExt + Unpin>(stream: &mut S) -> Option<Seen> {
    let mut buf = Vec::new();
    let head_end = loop {
        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let mut chunk = [0u8; 2048];
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let want: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < want {
        let mut chunk = [0u8; 2048];
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Seen { method, path, headers, body })
}

async fn write_reply<S: AsyncWriteExt + Unpin>(stream: &mut S, reply: Reply) {
    match reply {
        Reply::Full { status, headers, body } => {
            let mut head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
            for (name, value) in headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
        }
        Reply::Stall { sent, promised, silence } => {
            let head = format!("HTTP/1.1 200 X\r\nContent-Length: {promised}\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&vec![b'x'; sent]).await;
            let _ = stream.flush().await;
            tokio::time::sleep(silence).await;
        }
        Reply::Silent(silence) => tokio::time::sleep(silence).await,
    }
}
