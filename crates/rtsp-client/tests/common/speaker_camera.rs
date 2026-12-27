//! A camera with a speaker, on a real loopback socket: ONVIF Streaming
//! Specification 5.3.2.2 as a client meets it (F12A3). DESCRIBE with
//! `Require: www.onvif.org/ver20/backchannel` answers a video line and an
//! `a=sendonly` audio line; SETUP of that line, PLAY, then the client's RTP
//! arrives interleaved on the connection and is recorded. The behaviours that
//! real cameras have are switches: the feature refused with 551, Basic and
//! Digest credentials, a session limit (453, 461), a camera that stops
//! reading, one that hangs up, one that never answers its SETUP.
//!
//! The same stand-in is what `crates/core`'s conformance suite runs against,
//! through [`crate::common::speaker`]'s fixture.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use md5::{Digest, Md5};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::camera::header;

const REALM: &str = "cam";
const NONCE: &str = "0123456789abcdef0123456789abcdef";

/// What the camera asks of a client.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Login {
    #[default]
    None,
    Basic(&'static str, &'static str),
    Digest(&'static str, &'static str),
}

/// How the camera behaves; changed while it runs with [`SpeakerCamera::set`].
#[derive(Clone, Debug)]
pub struct Behaviour {
    /// Answers `551` to a request that names the backchannel.
    pub refuse_require: bool,
    /// The credentials it wants.
    pub login: Login,
    /// A status it answers to the speaker's SETUP (453, 461).
    pub setup_status: Option<u16>,
    /// The rtpmap lines of the audio line: `8 PCMA/8000`.
    pub formats: Vec<&'static str>,
    /// The camera answers 400 to a request with a `Require` header.
    pub choke_on_require: bool,
    /// Whether its answer to the backchannel request holds a speaker line (a
    /// camera that knows the feature and has no speaker answers without one).
    pub speaker: bool,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            refuse_require: false,
            login: Login::None,
            setup_status: None,
            formats: vec!["8 PCMA/8000"],
            choke_on_require: false,
            speaker: true,
        }
    }
}

/// One RTP packet the speaker received.
#[derive(Clone, Debug)]
pub struct Packet {
    pub payload_type: u8,
    pub marker: bool,
    pub sequence: u16,
    /// The RTP timestamp minus the session's first one (retina starts at a random offset).
    pub timestamp: u32,
    pub ssrc: u32,
    pub payload: Vec<u8>,
}

#[derive(Default)]
struct Shared {
    behaviour: Mutex<Behaviour>,
    heads: Mutex<Vec<String>>,
    packets: Mutex<Vec<Packet>>,
    rtcp: AtomicUsize,
    open: AtomicUsize,
    started: AtomicUsize,
    probes: AtomicUsize,
    connections: AtomicUsize,
    stalled: AtomicBool,
    hang_next_setup: AtomicBool,
    fail_next_setup: Mutex<Option<u16>>,
}

pub struct SpeakerCamera {
    pub port: u16,
    shared: Arc<Shared>,
    hang_up: watch::Sender<u64>,
    task: JoinHandle<()>,
}

impl Drop for SpeakerCamera {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl SpeakerCamera {
    pub async fn start() -> Self {
        Self::start_with(Behaviour::default()).await
    }

    pub async fn start_with(behaviour: Behaviour) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared { behaviour: Mutex::new(behaviour), ..Shared::default() });
        let (hang_up, _) = watch::channel(0_u64);
        let (state, hang) = (shared.clone(), hang_up.clone());
        let task = tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else { return };
                state.connections.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(serve(socket, port, state.clone(), hang.subscribe()));
            }
        });
        Self { port, shared, hang_up, task }
    }

    pub fn url(&self, userinfo: &str, fragment: &str) -> String {
        let at = if userinfo.is_empty() { String::new() } else { format!("{userinfo}@") };
        format!("rtsp://{at}127.0.0.1:{}/cam{fragment}", self.port)
    }

    pub fn set(&self, change: impl FnOnce(&mut Behaviour)) {
        change(&mut self.shared.behaviour.lock().unwrap());
    }

    pub fn heads(&self) -> Vec<String> {
        self.shared.heads.lock().unwrap().clone()
    }

    /// The requests of one method, in order.
    pub fn requests(&self, method: &str) -> Vec<String> {
        self.heads().into_iter().filter(|head| head.starts_with(&format!("{method} "))).collect()
    }

    pub fn packets(&self) -> Vec<Packet> {
        self.shared.packets.lock().unwrap().clone()
    }

    pub fn rtcp_packets(&self) -> usize {
        self.shared.rtcp.load(Ordering::SeqCst)
    }

    pub fn open(&self) -> usize {
        self.shared.open.load(Ordering::SeqCst)
    }

    pub fn started(&self) -> usize {
        self.shared.started.load(Ordering::SeqCst)
    }

    pub fn probes(&self) -> usize {
        self.shared.probes.load(Ordering::SeqCst)
    }

    pub fn connections(&self) -> usize {
        self.shared.connections.load(Ordering::SeqCst)
    }

    pub fn stall(&self, stalled: bool) {
        self.shared.stalled.store(stalled, Ordering::SeqCst);
    }

    pub fn hang_next_setup(&self) {
        self.shared.hang_next_setup.store(true, Ordering::SeqCst);
    }

    pub fn fail_next_setup(&self, status: u16) {
        *self.shared.fail_next_setup.lock().unwrap() = Some(status);
    }

    /// Closes every open connection.
    pub fn hang_up(&self) {
        self.hang_up.send_modify(|generation| *generation += 1);
    }
}

fn sdp(behaviour: &Behaviour, backchannel: bool) -> String {
    let mut sdp = String::from(
        "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=Speaker camera\r\nt=0 0\r\na=control:*\r\n\
         m=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\na=recvonly\r\na=control:trackID=0\r\n",
    );
    if backchannel {
        let types: Vec<&str> = behaviour.formats.iter().filter_map(|f| f.split(' ').next()).collect();
        sdp.push_str(&format!("m=audio 0 RTP/AVP {}\r\n", types.join(" ")));
        for format in &behaviour.formats {
            sdp.push_str(&format!("a=rtpmap:{format}\r\n"));
        }
        sdp.push_str("a=control:trackID=1\r\na=sendonly\r\n");
    }
    sdp
}

fn authorized(login: &Login, head: &str) -> bool {
    let given = header(head, "Authorization");
    let mut parts = head.split(' ');
    let (method, target) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    match login {
        Login::None => true,
        Login::Basic(user, pass) => given == Some(&format!("Basic {}", STANDARD.encode(format!("{user}:{pass}")))),
        Login::Digest(user, pass) => {
            let Some(rest) = given.and_then(|a| a.strip_prefix("Digest ")) else { return false };
            let field = |name: &str| -> Option<String> {
                let value = &rest[rest.find(&format!("{name}="))? + name.len() + 1..];
                match value.strip_prefix('"') {
                    Some(quoted) => quoted.split('"').next().map(str::to_owned),
                    None => value.split(',').next().map(|v| v.trim().to_owned()),
                }
            };
            let md5 = |s: String| format!("{:x}", Md5::digest(s.as_bytes()));
            let (Some(u), Some(uri), Some(response)) = (field("username"), field("uri"), field("response")) else {
                return false;
            };
            if &u != user || field("nonce").as_deref() != Some(NONCE) || uri != target {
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

fn challenge(login: &Login) -> String {
    match login {
        Login::Digest(..) => format!("WWW-Authenticate: Digest realm=\"{REALM}\", nonce=\"{NONCE}\", qop=\"auth\"\r\n"),
        _ => format!("WWW-Authenticate: Basic realm=\"{REALM}\"\r\n"),
    }
}

/// What the connection has done: whether it holds a talking session.
#[derive(Default)]
struct Conn {
    /// The speaker's line was set up on this connection.
    set_up: bool,
    talking: bool,
    first_timestamp: Option<u32>,
}

async fn serve(mut socket: TcpStream, port: u16, shared: Arc<Shared>, mut hang: watch::Receiver<u64>) {
    let mut conn = Conn::default();
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    'serving: loop {
        // What the buffer holds: interleaved data (`$`) or a request.
        loop {
            if buf.first() == Some(&b'$') {
                if buf.len() < 4 {
                    break;
                }
                let len = usize::from(u16::from_be_bytes([buf[2], buf[3]]));
                if buf.len() < 4 + len {
                    break;
                }
                let frame: Vec<u8> = buf.drain(..4 + len).collect();
                record(&shared, &mut conn, frame[1], &frame[4..]);
                continue;
            }
            let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { break };
            let head = String::from_utf8_lossy(&buf[..end]).into_owned();
            buf.drain(..end + 4);
            let Some(reply) = answer(&shared, &mut conn, &head, port).await else { continue };
            if socket.write_all(reply.as_bytes()).await.is_err() {
                break 'serving;
            }
        }
        // A camera that stops reading its speaker line, once it plays, lets
        // the client's data pile up.
        while conn.talking && shared.stalled.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::select! {
            () = async { let _ = hang.changed().await; } => break,
            read = socket.read(&mut chunk) => match read {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            },
        }
    }
    if conn.talking {
        shared.open.fetch_sub(1, Ordering::SeqCst);
    }
}

fn record(shared: &Shared, conn: &mut Conn, channel: u8, body: &[u8]) {
    if channel % 2 == 1 {
        shared.rtcp.fetch_add(1, Ordering::SeqCst);
        return;
    }
    if body.len() < 12 {
        return;
    }
    let timestamp = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
    let first = *conn.first_timestamp.get_or_insert(timestamp);
    shared.packets.lock().unwrap().push(Packet {
        payload_type: body[1] & 0x7f,
        marker: body[1] & 0x80 != 0,
        sequence: u16::from_be_bytes([body[2], body[3]]),
        timestamp: timestamp.wrapping_sub(first),
        ssrc: u32::from_be_bytes([body[8], body[9], body[10], body[11]]),
        payload: body[12..].to_vec(),
    });
}

/// The reply to one request, or `None` for a request that is never answered.
async fn answer(shared: &Shared, conn: &mut Conn, head: &str, port: u16) -> Option<String> {
    shared.heads.lock().unwrap().push(head.to_owned());
    let behaviour = shared.behaviour.lock().unwrap().clone();
    let cseq = header(head, "CSeq").unwrap_or("0");
    let method = head.split(' ').next().unwrap_or_default();
    let status = |line: &str, extra: &str| Some(format!("RTSP/1.0 {line}\r\nCSeq: {cseq}\r\n{extra}\r\n"));
    let asked = header(head, "Require").is_some_and(|r| r.contains("www.onvif.org/ver20/backchannel"));
    if method == "TEARDOWN" {
        if std::mem::take(&mut conn.talking) {
            shared.open.fetch_sub(1, Ordering::SeqCst);
        }
        return status("200 OK", "Session: 12345678\r\n");
    }
    if !authorized(&behaviour.login, head) {
        return status("401 Unauthorized", &challenge(&behaviour.login));
    }
    if asked && behaviour.refuse_require {
        return status("551 Option not supported", "Unsupported: www.onvif.org/ver20/backchannel\r\n");
    }
    if asked && behaviour.choke_on_require {
        return status("400 Bad Request", "");
    }
    match method {
        "DESCRIBE" => {
            if asked {
                shared.probes.fetch_add(1, Ordering::SeqCst);
            }
            let body = sdp(&behaviour, asked && behaviour.speaker);
            status(
                "200 OK",
                &format!(
                    "Content-Base: rtsp://127.0.0.1:{port}/cam/\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\n",
                    body.len()
                ),
            )
            .map(|reply| reply + &body)
        }
        "SETUP" => {
            let speaker = head.contains("trackID=1");
            if speaker {
                if shared.hang_next_setup.swap(false, Ordering::SeqCst) {
                    return None;
                }
                let failure = shared.fail_next_setup.lock().unwrap().take().or(behaviour.setup_status);
                if let Some(code) = failure {
                    return status(&format!("{code} Refused"), "");
                }
            }
            conn.set_up |= speaker;
            let transport = header(head, "Transport").unwrap_or_default().to_owned();
            status("200 OK", &format!("Session: 12345678;timeout=60\r\nTransport: {transport}\r\n"))
        }
        "PLAY" => {
            if conn.set_up && !conn.talking {
                conn.talking = true;
                shared.started.fetch_add(1, Ordering::SeqCst);
                shared.open.fetch_add(1, Ordering::SeqCst);
            }
            status("200 OK", "Session: 12345678\r\nRTP-Info: url=rtsp://127.0.0.1/cam/trackID=1\r\n")
        }
        _ => status("200 OK", "Session: 12345678\r\n"),
    }
}
