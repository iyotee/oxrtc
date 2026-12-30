//! A Home Assistant in Rust: a real WebSocket server on `127.0.0.1:0` that
//! speaks the protocol of [`crate::ws::conn`] for a table of cameras, with
//! Home Assistant's wrong-login ban, and delays, cuts and silences on request.
//! It runs every CI-shaped test of this crate and is the bench's Home
//! Assistant; each behaviour it imitates was first read in (or recorded from)
//! Home Assistant 2026.11.3. Never in a release build of the server.

// A stand-in for the proofs, never in a server build: it reads its own test
// peers' JSON by key and a missing key is the answer `null`, which is what
// serde_json's indexing gives.
#![allow(clippy::indexing_slicing)]

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oxrtc_net::ServerTls;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

mod session;
pub mod webrtc;

pub use webrtc::{FakeAnswer, FakeWebrtc};

/// A camera entity of the stand-in.
#[derive(Debug, Clone)]
pub struct FakeCamera {
    /// `camera.front_door`.
    pub entity_id: String,
    /// Its friendly name.
    pub name: String,
    /// What `camera/capabilities` answers (`hls`, `web_rtc`).
    pub stream_types: Vec<String>,
}

impl FakeCamera {
    /// A camera that offers `stream_types`.
    pub fn new(entity_id: &str, name: &str, stream_types: &[&str]) -> Self {
        Self {
            entity_id: entity_id.to_owned(),
            name: name.to_owned(),
            stream_types: stream_types.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

/// A self-signed certificate for `names` (host names or addresses), as what
/// the stand-in serves and as the PEM a client trusts through `hass.ca_file`.
#[allow(clippy::expect_used)]
pub fn self_signed(names: &[&str]) -> (ServerTls, String) {
    let identity = oxrtc_net::testing::identity(names);
    let tls = ServerTls::from_pem(identity.cert_pem.as_bytes(), identity.key_pem.as_bytes(), &["http/1.1"])
        .expect("a certificate made for the proofs is accepted");
    (tls, identity.cert_pem)
}

/// What the stand-in serves.
#[derive(Debug, Clone)]
pub struct FakeConfig {
    /// The long-lived access token it accepts.
    pub token: String,
    /// The cameras.
    pub cameras: Vec<FakeCamera>,
    /// Other entities (`light.kitchen`), to show a listing filters by domain.
    pub others: Vec<(String, String)>,
    /// Wrong logins from one address before it is refused with HTTP 403 (Home
    /// Assistant's `ip_ban_enabled`, `login_attempts_threshold`); `None`: no ban.
    pub ban_after: Option<usize>,
    /// The version it announces.
    pub version: String,
    /// The certificate it serves: `wss://` and `https://` (see [`self_signed`]); `None`: plain.
    pub tls: Option<ServerTls>,
    /// The path of its WebSocket: `/api/websocket`, or `/core/websocket` as the
    /// Supervisor's proxy has it.
    pub ws_path: String,
    /// What `camera/webrtc/*` answers.
    pub webrtc: FakeWebrtc,
}

impl Default for FakeConfig {
    fn default() -> Self {
        Self {
            token: "fake-long-lived-token".to_owned(),
            cameras: vec![
                FakeCamera::new("camera.front_door", "Front door", &["hls", "web_rtc"]),
                FakeCamera::new("camera.garage", "Garage", &["hls"]),
            ],
            others: vec![("light.kitchen".to_owned(), "Kitchen".to_owned())],
            ban_after: None,
            version: "2026.11.3".to_owned(),
            tls: None,
            ws_path: "/api/websocket".to_owned(),
            webrtc: FakeWebrtc::default(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Controls {
    /// Every command waits this many milliseconds before it is answered.
    pub delay_ms: AtomicU64,
    /// A ping is not answered.
    pub mute_pong: AtomicBool,
    /// No command is answered (a ping still is, unless muted).
    pub hold_answers: AtomicBool,
    /// The next `camera/capabilities` answer is this many bytes long.
    pub oversize_bytes: AtomicUsize,
    /// HTTP 503 to every upgrade (Home Assistant starting).
    pub starting: AtomicBool,
    /// Frames of a batch (`[...]`) instead of single messages.
    pub batch: AtomicBool,
    /// Every login that succeeds is followed by a close frame, code 1001.
    pub going_away: AtomicBool,
}

#[derive(Default)]
pub(crate) struct Counters {
    pub connections: AtomicUsize,
    pub logins_ok: AtomicUsize,
    pub logins_bad: AtomicUsize,
    pub refused_banned: AtomicUsize,
    pub open: AtomicUsize,
    pub commands: Mutex<HashMap<String, usize>>,
}

pub(crate) struct State {
    pub config: FakeConfig,
    pub controls: Controls,
    pub counters: Counters,
    pub wrong: Mutex<HashMap<IpAddr, usize>>,
    pub cut: watch::Sender<u64>,
    pub seen: webrtc::Seen,
}

/// The running stand-in.
pub struct FakeHa {
    addr: SocketAddr,
    state: Arc<State>,
    cancel: CancellationToken,
}

impl FakeHa {
    /// Starts it on a free loopback port.
    pub async fn start(config: FakeConfig) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let (cut, _) = watch::channel(0);
        let state = Arc::new(State {
            config,
            controls: Controls::default(),
            counters: Counters::default(),
            wrong: Mutex::default(),
            cut,
            seen: webrtc::Seen::default(),
        });
        let cancel = CancellationToken::new();
        let (task_state, task_cancel) = (state.clone(), cancel.clone());
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = task_cancel.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((tcp, peer)) = accepted else { continue };
                        tokio::spawn(session::serve(tcp, peer.ip(), task_state.clone(), task_cancel.clone()));
                    }
                }
            }
        });
        Ok(Self { addr, state, cancel })
    }

    /// The address it listens on.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `http://127.0.0.1:port` (`https` with a certificate), as `hass.url` takes it.
    pub fn url(&self) -> String {
        format!("{}://{}", if self.state.config.tls.is_some() { "https" } else { "http" }, self.addr)
    }

    /// `ws://127.0.0.1:port/api/websocket` (`wss` with a certificate).
    pub fn ws_url(&self) -> String {
        let scheme = if self.state.config.tls.is_some() { "wss" } else { "ws" };
        format!("{scheme}://{}{}", self.addr, self.state.config.ws_path)
    }

    /// The token it accepts.
    pub fn token(&self) -> &str {
        &self.state.config.token
    }

    /// Connections accepted so far (any outcome).
    pub fn connections(&self) -> usize {
        self.state.counters.connections.load(Ordering::SeqCst)
    }

    /// Connections open right now.
    pub fn open(&self) -> usize {
        self.state.counters.open.load(Ordering::SeqCst)
    }

    /// Logins that were accepted and refused.
    pub fn logins(&self) -> (usize, usize) {
        let c = &self.state.counters;
        (c.logins_ok.load(Ordering::SeqCst), c.logins_bad.load(Ordering::SeqCst))
    }

    /// Connections turned away with 403 because their address is banned.
    pub fn refused_banned(&self) -> usize {
        self.state.counters.refused_banned.load(Ordering::SeqCst)
    }

    /// How many commands of this type arrived.
    pub fn commands(&self, kind: &str) -> usize {
        self.state.counters.commands.lock().map_or(0, |m| m.get(kind).copied().unwrap_or(0))
    }

    /// The SDP of each `camera/webrtc/offer` received, in order.
    pub fn offers(&self) -> Vec<String> {
        self.state.seen.offers.lock().map(|o| o.clone()).unwrap_or_default()
    }

    /// `(session id, candidate line)` of each `camera/webrtc/candidate` received; an empty line ends them.
    pub fn candidates_received(&self) -> Vec<(String, String)> {
        self.state.seen.candidates.lock().map(|c| c.clone()).unwrap_or_default()
    }

    /// The `sdpMid` of each `camera/webrtc/candidate` received.
    pub fn candidate_mids_received(&self) -> Vec<String> {
        self.state.seen.candidate_mids.lock().map(|c| c.clone()).unwrap_or_default()
    }

    /// Offer subscriptions open now (a session Home Assistant would still hold).
    pub fn webrtc_sessions(&self) -> usize {
        self.state.seen.sessions.load(Ordering::SeqCst)
    }

    /// Offer subscriptions ever opened.
    pub fn webrtc_opened(&self) -> usize {
        self.state.seen.opened.load(Ordering::SeqCst)
    }

    /// Every command waits `delay` before its answer.
    pub fn set_delay(&self, delay: Duration) {
        self.state.controls.delay_ms.store(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX), Ordering::SeqCst);
    }

    /// A ping is (not) answered.
    pub fn mute_pong(&self, mute: bool) {
        self.state.controls.mute_pong.store(mute, Ordering::SeqCst);
    }

    /// Commands are (not) answered.
    pub fn hold_answers(&self, hold: bool) {
        self.state.controls.hold_answers.store(hold, Ordering::SeqCst);
    }

    /// The next capabilities answer is `bytes` long.
    pub fn oversize_next_answer(&self, bytes: usize) {
        self.state.controls.oversize_bytes.store(bytes, Ordering::SeqCst);
    }

    /// Upgrades are answered with HTTP 503.
    pub fn set_starting(&self, starting: bool) {
        self.state.controls.starting.store(starting, Ordering::SeqCst);
    }

    /// Several messages go out as one JSON array.
    pub fn set_batch(&self, batch: bool) {
        self.state.controls.batch.store(batch, Ordering::SeqCst);
    }

    /// A login that succeeds is followed by a close frame with code 1001, as
    /// Home Assistant does while it stops.
    pub fn set_going_away(&self, going_away: bool) {
        self.state.controls.going_away.store(going_away, Ordering::SeqCst);
    }

    /// Cuts every open connection (no close frame).
    pub fn cut_connections(&self) {
        self.state.cut.send_modify(|n| *n += 1);
    }

    /// Forgets the wrong logins and the ban.
    pub fn lift_ban(&self) {
        if let Ok(mut wrong) = self.state.wrong.lock() {
            wrong.clear();
        }
    }
}

impl Drop for FakeHa {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
