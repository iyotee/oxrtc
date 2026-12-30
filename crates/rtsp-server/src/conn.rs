//! One RTSP connection: the read loop, request dispatch, and the session it
//! holds (a reader or a publisher, at most one per connection).

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::paths::{RtspTarget, rtsp_target};
use oxrtc_core::{CancellationToken, SilentEntry};
use rtsp_types::headers::{PUBLIC, SESSION, UNSUPPORTED};
use rtsp_types::{Method, Request, Response, StatusCode};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::time::Instant;

use crate::auth::{Gate, Verdict, publishes};
use crate::framing::{Framer, FramingError, Incoming};
use crate::outbox::{self, Outbox, QUEUE_BYTES, QUEUE_ITEMS};
use crate::reader::{Next, Reader};
use crate::recorder::Recorder;
use crate::recorder_named::Rejected;
use crate::wire::{self, bare, reply};
use crate::{PeerInfo, Shared};
use crate::{talk, talk_sdp};

/// A response.
pub(crate) type Reply = Response<Vec<u8>>;
/// A request.
pub(crate) type Req = Request<Vec<u8>>;

/// How long a response may wait for room in the write queue.
const RESPONSE_WAIT: Duration = Duration::from_secs(5);
/// How long queued bytes may take to drain once the connection ends.
const DRAIN_WAIT: Duration = Duration::from_secs(1);
/// How long an answer to a wrong credential is held back.
const AUTH_FAILURE_DELAY: Duration = Duration::from_millis(250);
/// Bytes read from the socket at a time.
const READ_CHUNK: usize = 16 * 1024;

const PUBLIC_METHODS: &str = "OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN, GET_PARAMETER, SET_PARAMETER, ANNOUNCE, RECORD";

/// What a connection holds.
pub(crate) enum State {
    /// No session.
    Idle,
    /// A reader, from `DESCRIBE` on.
    Reader(Box<Reader>),
    /// A publisher, from `ANNOUNCE` on.
    Recorder(Box<Recorder>),
}

/// Whether a peer is on this machine, however its address is spelled: an IPv4
/// peer of a dual-stack socket reads `::ffff:127.0.0.1`. The one reading, for
/// who may publish and who is let in unchecked (`rtsp.local_auth: false`).
pub(crate) fn is_loopback(ip: std::net::IpAddr) -> bool {
    ip.to_canonical().is_loopback()
}

/// What the request URI asks for: its path percent-decoded and without its
/// slashes, and its query. One reading for every entry point (reader,
/// publisher, credential check): `oxrtc_core::paths::rtsp_target`. A URI whose
/// path does not decode is no target.
pub(crate) fn request_target(request: &Req) -> Option<RtspTarget> {
    let uri = request.request_uri()?;
    rtsp_target(uri.path(), uri.query()).ok()
}

/// The path of the request URI without its slashes (decoded), and its query.
pub(crate) fn target(request: &Req) -> Option<(String, String)> {
    let target = request_target(request)?;
    Some((target.path().to_owned(), target.query().to_owned()))
}

/// Serves one connection over any stream: a TCP socket, what TLS made of one
/// (RTSPS), or what a tunnel will make of one. `peer` says whose it is and
/// what carried it; nothing below this function sees the socket.
pub(crate) async fn serve<S>(
    socket: S,
    peer: PeerInfo,
    shared: Arc<Shared>,
    cancel: CancellationToken,
    mut silent: SilentEntry,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut read, write) = tokio::io::split(socket);
    let (outbox, inbox) = outbox::outbox(QUEUE_ITEMS, QUEUE_BYTES);
    let writer_done = CancellationToken::new();
    let writer = tokio::spawn(outbox::write_loop(inbox, write, shared.config.session_timeout, writer_done.clone()));
    let mut conn = Conn {
        session_id: session_id(),
        shared,
        peer,
        outbox,
        state: State::Idle,
        gate: Gate::default(),
        refused: false,
    };
    let reason = conn.run(&mut read, &cancel, &writer_done, &mut silent).await;
    tracing::debug!(peer = %peer.addr, via = ?peer.via, reason, "rtsp: connection closed");
    drop(conn);
    // Let the queued responses go out, but not forever.
    let abort = writer.abort_handle();
    if tokio::time::timeout(DRAIN_WAIT, writer).await.is_err() {
        abort.abort();
    }
}

fn session_id() -> String {
    let mut id = String::with_capacity(16);
    let _ = write!(id, "{:016x}", fastrand::u64(..));
    id
}

struct Conn {
    shared: Arc<Shared>,
    peer: PeerInfo,
    outbox: Outbox,
    session_id: String,
    state: State,
    gate: Gate,
    /// Set by a request whose credential was wrong: its answer is held back
    /// and the connection closes after it.
    refused: bool,
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Resolves when a server that is full lets this connection go for a newcomer; never once it has spoken.
async fn let_go(silent: &SilentEntry) {
    if silent.is_silent() {
        silent.evicted().await;
    } else {
        std::future::pending::<()>().await;
    }
}

async fn ended(token: Option<CancellationToken>) {
    match token {
        Some(token) => token.cancelled_owned().await,
        None => std::future::pending().await,
    }
}

impl Conn {
    async fn run<R: AsyncRead + Unpin>(
        &mut self,
        read: &mut R,
        cancel: &CancellationToken,
        writer_done: &CancellationToken,
        silent: &mut SilentEntry,
    ) -> &'static str {
        let mut framer = Framer::new(self.shared.config.max_request_bytes);
        let mut chunk = vec![0u8; READ_CHUNK];
        let mut last_activity = Instant::now();
        // When the message at the front of the buffer started to arrive.
        let mut message_since: Option<Instant> = None;
        loop {
            let mut consumed = false;
            loop {
                match framer.next() {
                    Ok(Some(message)) => {
                        consumed = true;
                        if let Err(reason) = self.handle(message, cancel).await {
                            return reason;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        let (status, reason) = match error {
                            FramingError::TooLarge => (StatusCode::RequestMessageBodyTooLarge, "request too large"),
                            FramingError::Malformed => (StatusCode::BadRequest, "malformed request"),
                        };
                        let _ = self.outbox.send(bare(status), RESPONSE_WAIT).await;
                        return reason;
                    }
                }
            }
            message_since = match (framer.pending(), message_since) {
                (false, _) => None,
                // What follows a message handled now arrived with it; the
                // time spent handling it is not the peer's.
                (true, _) if consumed => Some(Instant::now()),
                (true, Some(since)) => Some(since),
                (true, None) => Some(last_activity),
            };
            // checked: a configured `Duration::MAX` means "never", not a panic.
            // Until its first byte a connection has the shorter time.
            let idle_for = if silent.is_silent() {
                self.shared.config.first_byte_timeout.min(self.shared.config.session_timeout)
            } else {
                match &self.state {
                    // What a publisher asked for with `?timeout=`.
                    State::Recorder(recorder) if recorder.recording => {
                        recorder.idle().unwrap_or(self.shared.config.session_timeout)
                    }
                    _ => self.shared.config.session_timeout,
                }
            };
            let idle = self.heard(last_activity).checked_add(idle_for);
            let slow = message_since.and_then(|since| since.checked_add(self.shared.config.request_timeout));
            let (deadline, session_end) = match &self.state {
                State::Idle => (None, None),
                State::Reader(reader) => (reader.deadline(), None),
                State::Recorder(recorder) => (recorder.deadline(), Some(recorder.session_token())),
            };
            let goodbye = match &self.state {
                State::Reader(reader) => reader.udp_goodbye(),
                State::Recorder(recorder) => recorder.udp_goodbye(),
                State::Idle => None,
            };
            let (reorder_at, silent_at) = match &self.state {
                State::Recorder(recorder) => (recorder.reorder_deadline(), recorder.silent_at()),
                _ => (None, None),
            };
            let evicted = match &self.state {
                State::Reader(reader) => Some(reader.eviction()),
                _ => None,
            };
            let room = framer.room().min(READ_CHUNK);
            let window = chunk.get_mut(..room.max(1)).unwrap_or_default();
            tokio::select! {
                biased;
                () = cancel.cancelled() => return "server shutdown",
                () = writer_done.cancelled() => return "write failed",
                () = let_go(silent) => return "let go for a newcomer",
                () = ended(evicted) => return "reader let go for a newcomer",
                () = ended(goodbye) => return "client said goodbye over RTCP",
                () = ended(session_end) => return "publication ended",
                () = sleep_until(idle) => {
                    // A UDP reader's report may have come while this slept.
                    if self.heard(last_activity).checked_add(idle_for).is_some_and(|at| at > Instant::now()) {
                        continue;
                    }
                    return "session timeout";
                }
                () = sleep_until(slow) => {
                    let _ = self.outbox.send(bare(StatusCode::RequestTimeout), RESPONSE_WAIT).await;
                    return "request too slow";
                }
                () = sleep_until(deadline) => return "no PLAY or RECORD in time",
                () = sleep_until(silent_at) => return "publisher silent over UDP",
                () = sleep_until(reorder_at) => {
                    if let State::Recorder(recorder) = &mut self.state {
                        recorder.flush_due();
                    }
                }
                read = read.read(window), if room > 0 => match read {
                    Ok(0) | Err(_) => return "peer closed",
                    Ok(n) => {
                        silent.spoke();
                        framer.extend(window.get(..n).unwrap_or_default());
                        last_activity = Instant::now();
                    }
                },
                // A reader is fed only while the socket keeps up: beyond, its
                // frames wait in its subscription's queue (the recorder's
                // budget), not here.
                () = self.outbox.written(), if !self.outbox.has_room() => {}
                next = next_event(&mut self.state, self.outbox.has_room()) => match next {
                    Next::Media(event) => {
                        if let State::Reader(reader) = &mut self.state
                            && let Err(reason) = reader.on_event(event, &self.outbox)
                        {
                            return reason;
                        }
                    }
                    Next::Talk(reason) => return reason,
                    Next::Datagram(datagram) => {
                        if let State::Recorder(recorder) = &mut self.state {
                            recorder.on_datagram(datagram);
                        }
                    }
                },
            }
        }
    }

    /// When the peer was last heard: its last bytes on the connection, or,
    /// for a reader over UDP, its last receiver report (MediaMTX keeps a
    /// session alive by either).
    fn heard(&self, last_activity: Instant) -> Instant {
        match &self.state {
            State::Reader(reader) => reader.last_udp_report().map_or(last_activity, |at| at.max(last_activity)),
            State::Recorder(recorder) => recorder.last_udp_heard().map_or(last_activity, |at| at.max(last_activity)),
            State::Idle => last_activity,
        }
    }

    async fn handle(&mut self, message: Incoming, cancel: &CancellationToken) -> Result<(), &'static str> {
        match message {
            Incoming::Request(request) => {
                // A DESCRIBE may wait for a source's tracks: never past shutdown.
                let mut refused = false;
                let recording = matches!(self.state, State::Recorder(_));
                let response = tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err("server shutdown"),
                    response = async {
                        match self.gate.check(&self.shared, self.peer.addr, &request, recording) {
                            Verdict::Allowed => {
                                let response = self.dispatch(&request).await;
                                if std::mem::take(&mut self.refused) {
                                    refused = true;
                                    Self::refuse(self.shared.clone(), self.peer.addr).await;
                                }
                                response
                            }
                            Verdict::Challenge(response) => response,
                            Verdict::Refused(response) => {
                                refused = true;
                                Self::refuse(self.shared.clone(), self.peer.addr).await;
                                response
                            }
                        }
                    } => response,
                };
                let close = response.status() == StatusCode::Forbidden || refused;
                // Waiting for room behind a stuck reader must not hold the
                // connection (and its subscription) past shutdown either.
                let sent = tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err("server shutdown"),
                    sent = self.outbox.send(wire::encode(&response), RESPONSE_WAIT) => sent,
                };
                if !sent {
                    return Err("write queue stuck");
                }
                if close { Err("forbidden") } else { Ok(()) }
            }
            Incoming::Data { channel, payload } => {
                match &mut self.state {
                    State::Recorder(recorder) => recorder.on_data(channel, &payload),
                    State::Reader(reader) => reader.on_data(channel, &payload),
                    State::Idle => {}
                }
                Ok(())
            }
            Incoming::Ignored => Ok(()),
        }
    }

    /// A wrong credential: counted, said once per interval (never with the
    /// credential), and answered after a pause, so guessing is slow.
    async fn refuse(shared: Arc<Shared>, peer: SocketAddr) {
        if let Some(refused) = shared.bad_credentials.refused() {
            tracing::warn!(%peer, refused, "rtsp: client refused, wrong credentials");
        }
        tokio::time::sleep(AUTH_FAILURE_DELAY).await;
    }

    fn session_header(&self) -> String {
        format!("{};timeout={}", self.session_id, self.shared.config.session_timeout.as_secs())
    }

    /// Whether the request names another session than ours.
    fn foreign_session(&self, request: &Req) -> bool {
        let Some(value) = request.header(&SESSION) else { return false };
        let id = value.as_str().split(';').next().unwrap_or_default().trim();
        !matches!(self.state, State::Idle) && id != self.session_id
    }

    /// `551 Option not supported`, naming what is not (RFC 2326 section 11.1).
    fn unsupported(&self, request: &Req, requires: &talk_sdp::Requires) -> Reply {
        let mut names = requires.unsupported(talk::enabled(&self.shared));
        if names.is_empty() {
            // More tags than were read: they are all unknown, and none is named.
            names.push("unknown".to_owned());
        }
        tracing::debug!(peer = %self.peer.addr, tags = names.len(), "rtsp: Require refused");
        reply(request, StatusCode::OptionNotSupported).header(UNSUPPORTED, names.join(",")).build(Vec::new())
    }

    async fn dispatch(&mut self, request: &Req) -> Reply {
        if self.foreign_session(request) {
            return reply(request, StatusCode::SessionNotFound).build(Vec::new());
        }
        let session = self.session_header();
        if matches!(request.method(), Method::Describe | Method::Setup | Method::Play) {
            let requires = talk_sdp::requires(request);
            if !requires.is_served(talk::enabled(&self.shared)) {
                return self.unsupported(request, &requires);
            }
        }
        match request.method() {
            Method::Options => reply(request, StatusCode::Ok).header(PUBLIC, PUBLIC_METHODS).build(Vec::new()),
            Method::GetParameter | Method::SetParameter => {
                reply(request, StatusCode::Ok).header(SESSION, session).build(Vec::new())
            }
            Method::Describe => {
                // One upstream per connection: a new DESCRIBE replaces the old.
                self.state = State::Idle;
                match Reader::describe(&self.shared, self.peer.addr, request).await {
                    Ok((reader, response)) => {
                        self.state = State::Reader(Box::new(reader));
                        response
                    }
                    Err(response) => response,
                }
            }
            Method::Announce => {
                self.state = State::Idle;
                // A name is the ingest's to judge; a one-time token (and every
                // `ANNOUNCE` where nothing publishes by name) is the registry's.
                let result = if self.shared.ingest.is_some() && !publishes(request) {
                    Recorder::announce_named(&self.shared, &mut self.gate, self.peer.addr, request)
                } else {
                    Recorder::announce(&self.shared, self.peer.addr, request).map_err(Rejected::Answer)
                };
                match result {
                    Ok((recorder, response)) => {
                        self.state = State::Recorder(Box::new(recorder));
                        response
                    }
                    Err(Rejected::Answer(response)) => response,
                    Err(Rejected::Refuse(response)) => {
                        self.refused = true;
                        response
                    }
                }
            }
            Method::Setup => match &mut self.state {
                State::Reader(reader) => reader.setup(request, &session, &self.shared, self.peer.addr.ip()),
                State::Recorder(recorder) => recorder.setup(request, &session, &self.shared, self.peer.addr.ip()),
                State::Idle => reply(request, StatusCode::MethodNotValidInThisState).build(Vec::new()),
            },
            Method::Play => match &mut self.state {
                State::Reader(reader) => reader.play(request, &session),
                _ => reply(request, StatusCode::MethodNotValidInThisState).build(Vec::new()),
            },
            Method::Record => match &mut self.state {
                State::Recorder(recorder) => recorder.record(request, &session),
                _ => reply(request, StatusCode::MethodNotValidInThisState).build(Vec::new()),
            },
            Method::Teardown => {
                self.state = State::Idle;
                reply(request, StatusCode::Ok).build(Vec::new())
            }
            _ => reply(request, StatusCode::NotImplemented).build(Vec::new()),
        }
    }
}

/// What a reader waits for next: a frame of its stream while it plays and the
/// write queue has room, the end of its back channel's line always; pending
/// for any other state.
async fn next_event(state: &mut State, room: bool) -> Next {
    match state {
        State::Reader(reader) => reader.next(room).await,
        State::Recorder(recorder) => Next::Datagram(recorder.next_datagram().await),
        State::Idle => std::future::pending().await,
    }
}
