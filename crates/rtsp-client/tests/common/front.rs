//! A tunnel front: the server side of RTSP over WebSocket and over HTTP, in
//! front of any RTSP server on the loopback (the fake camera, go2rtc, MediaMTX).
//! It records the head of every request it reads, so a test says what the
//! client asked.
#![allow(dead_code, missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use md5::{Digest, Md5};
use oxrtc_rtsp_tunnel::head::{Expect, Head, Start, parse_head};
use oxrtc_rtsp_tunnel::quicktime::{self, Half};
use oxrtc_rtsp_tunnel::{pump, pump_http, websocket};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

/// What the front asks of a client.
#[derive(Clone)]
pub enum Auth {
    None,
    Basic {
        user: String,
        pass: String,
    },
    Digest {
        user: String,
        pass: String,
    },
    /// Answers every request with this status and a `Location` header.
    Redirect(u16),
}

const REALM: &str = "front";
const NONCE: &str = "0123456789abcdef0123456789abcdef";

pub struct TunnelFront {
    pub port: u16,
    heads: Arc<Mutex<Vec<String>>>,
    task: JoinHandle<()>,
}

impl Drop for TunnelFront {
    fn drop(&mut self) {
        self.task.abort();
    }
}

type Pending = Arc<Mutex<HashMap<String, (Option<(Box<dyn Wire>, Vec<u8>)>, Option<(Box<dyn Wire>, Vec<u8>)>)>>>;

trait Wire: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Wire for T {}

impl TunnelFront {
    /// A front on a free port, tunnelling to the RTSP server on `backend`.
    pub async fn start(backend: u16, auth: Auth, tls: Option<TlsAcceptor>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let heads = Arc::new(Mutex::new(Vec::new()));
        let log = heads.clone();
        let pending: Pending = Arc::default();
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (log, auth, pending, tls) = (log.clone(), auth.clone(), pending.clone(), tls.clone());
                tokio::spawn(async move {
                    match tls {
                        None => serve(socket, backend, auth, log, pending).await,
                        Some(acceptor) => {
                            if let Ok(secured) = acceptor.accept(socket).await {
                                serve(secured, backend, auth, log, pending).await;
                            }
                        }
                    }
                });
            }
        });
        Self { port, heads, task }
    }

    /// The head of every request read so far, as text.
    pub fn heads(&self) -> Vec<String> {
        self.heads.lock().unwrap().clone()
    }
}

/// A header of a recorded head.
pub fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

async fn read_head<S: AsyncRead + Unpin>(socket: &mut S) -> Option<(Head, Vec<u8>, String)> {
    let mut seen = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        if let Ok(Some((head, used))) = parse_head(&seen, Expect::Request) {
            let text = String::from_utf8_lossy(seen.get(..used)?).into_owned();
            return Some((head, seen.split_off(used), text));
        }
        match socket.read(&mut buf).await {
            Ok(0) | Err(_) => return None,
            Ok(n) => seen.extend_from_slice(&buf[..n]),
        }
    }
}

fn authorized(auth: &Auth, head: &Head, method: &str, target: &str) -> bool {
    let given = head.header("Authorization");
    match auth {
        Auth::None | Auth::Redirect(_) => true,
        Auth::Basic { user, pass } => given == Some(&format!("Basic {}", STANDARD.encode(format!("{user}:{pass}")))),
        Auth::Digest { user, pass } => {
            let Some(rest) = given.and_then(|a| a.strip_prefix("Digest ")) else { return false };
            let field = |name: &str| -> Option<String> {
                let at = rest.find(&format!("{name}="))?;
                let value = &rest[at + name.len() + 1..];
                match value.strip_prefix('"') {
                    Some(quoted) => quoted.split('"').next().map(str::to_owned),
                    None => value.split(',').next().map(|v| v.trim().to_owned()),
                }
            };
            let md5 = |s: String| format!("{:x}", Md5::digest(s.as_bytes()));
            let (Some(u), Some(n), Some(uri), Some(response)) =
                (field("username"), field("nonce"), field("uri"), field("response"))
            else {
                return false;
            };
            if &u != user || n != NONCE || uri != target {
                return false;
            }
            let ha1 = md5(format!("{user}:{REALM}:{pass}"));
            let ha2 = md5(format!("{method}:{target}"));
            let expected = match (field("qop"), field("nc"), field("cnonce")) {
                (Some(qop), Some(nc), Some(cnonce)) => md5(format!("{ha1}:{NONCE}:{nc}:{cnonce}:{qop}:{ha2}")),
                _ => md5(format!("{ha1}:{NONCE}:{ha2}")),
            };
            response == expected
        }
    }
}

fn refusal(auth: &Auth) -> String {
    match auth {
        Auth::Redirect(status) => format!(
            "HTTP/1.1 {status} Moved\r\nLocation: http://127.0.0.1:9/elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
        Auth::Basic { .. } => "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"front\"\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
            .into(),
        _ => format!(
            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Digest realm=\"{REALM}\", nonce=\"{NONCE}\", qop=\"auth\", \
             algorithm=MD5\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    }
}

async fn serve<S: Wire + 'static>(
    mut socket: S,
    backend: u16,
    auth: Auth,
    log: Arc<Mutex<Vec<String>>>,
    pending: Pending,
) {
    let Some((head, rest, text)) = read_head(&mut socket).await else { return };
    log.lock().unwrap().push(text);
    let Start::Request { method, target, .. } = &head.start else { return };
    let (method, target) = (method.clone(), target.clone());
    if matches!(auth, Auth::Redirect(_)) || !authorized(&auth, &head, &method, &target) {
        let _ = socket.write_all(refusal(&auth).as_bytes()).await;
        return;
    }
    if websocket::is_upgrade(&head) {
        let Ok(backend) = TcpStream::connect(("127.0.0.1", backend)).await else { return };
        let Ok(upgrade) = websocket::read_upgrade(&head) else { return };
        if socket.write_all(&websocket::response(&upgrade)).await.is_err() {
            return;
        }
        let piped = pump::websocket(socket, rest, pump::Role::Server);
        forward(piped, backend).await;
    } else if quicktime::is_tunnel(&head) {
        let Ok(request) = quicktime::read_request(&head) else { return };
        // The GET is answered at once: the client reads that answer before it opens the POST.
        if request.half == Half::Get && socket.write_all(&quicktime::response(false)).await.is_err() {
            return;
        }
        let boxed: Box<dyn Wire> = Box::new(socket);
        let both = {
            let mut table = pending.lock().unwrap();
            let entry = table.entry(request.cookie.clone()).or_default();
            match request.half {
                Half::Get => entry.0 = Some((boxed, rest)),
                Half::Post => entry.1 = Some((boxed, rest)),
            }
            if entry.0.is_some() && entry.1.is_some() { table.remove(&request.cookie) } else { None }
        };
        if let Some((Some((get, _)), Some((post, post_rest)))) = both {
            let Ok(backend) = TcpStream::connect(("127.0.0.1", backend)).await else { return };
            forward(pump_http::server(get, post, post_rest), backend).await;
        }
    }
}

async fn forward(mut tunnel: tokio::io::DuplexStream, mut backend: TcpStream) {
    let _ = tokio::io::copy_bidirectional(&mut tunnel, &mut backend).await;
}
