//! The exchange every WebSocket signalling dialect of a pulled source runs
//! (F29 WS2, WS3): open the socket, offer, trickle candidates both ways,
//! wait for the answer, keep the socket until the peer connection is up.
//! What differs from one dialect to the next is the envelope the messages
//! travel in ([`Envelope`]), how long the socket stays after the connection
//! and what the dialect puts in the offer; the rest is written once.
//!
//! 1. The socket is opened ([`oxrtc_net::ws`]: [`CONNECT_TIMEOUT`] for the
//!    TCP connection, the TLS handshake and the upgrade together, no redirect,
//!    no `Origin`). The address's user and password go as `Basic`, a `#token`
//!    as a bearer, `#header=` as written; the certificate is verified unless
//!    `#insecure` or pinned by `#fingerprint=`.
//! 2. The session offers what the source asks for and the offer goes at once,
//!    never after a candidate (no candidate is sent before the offer: the
//!    candidates are held until it is written).
//! 3. Candidates trickle both ways, at most [`MAX_CANDIDATES`] each way, in
//!    the order they are found: media flows as soon as ICE does, with no wait
//!    for a complete offer. The answer is awaited [`ANSWER_TIMEOUT`]; a
//!    candidate the server sends before it is held and handed to the engine
//!    once it has the answer.
//! 4. The socket stays until the peer connection is up (or fails), plus the
//!    dialect's linger, and is then closed.
//!
//! No message here repeats the address, a header or the server's SDP.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use oxrtc_core::{CancellationToken, LocalCandidate, LocalCandidates, PeerConnector, PeerError, PeerSession};
use oxrtc_net::Tls;
use oxrtc_net::ws::{self, WebSocket, WsError, WsMessage, WsOptions};
use tokio::time::{Instant, timeout};
use tracing::debug;
use url::Url;

use super::dialect::{DialectRequest, DialectSession};
use super::go2rtc_ws_session::{Shared, WsSession};
use super::signal::{DecodeError, Envelope, Incoming, MAX_MESSAGE};
use super::spec::PullOptions;

/// The TCP connection, the TLS handshake and the upgrade, together.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the server has to answer the offer.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one message may take to be written.
pub const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the closing of the socket may take.
pub const CLOSE_GRACE: Duration = Duration::from_secs(1);
/// Candidates sent, and candidates taken, in one session.
pub const MAX_CANDIDATES: usize = 64;

/// The one rule of the credential both WebSocket dialects check at build: a
/// `#token` and a `#header=Authorization` both set the same header.
pub fn validate_credentials(options: &PullOptions) -> Result<(), oxrtc_core::SpecError> {
    let own_authorization = options.headers.iter().any(|h| h.name.eq_ignore_ascii_case("authorization"));
    if options.token.is_some() && own_authorization {
        return Err(oxrtc_core::SpecError::Invalid(
            "#token and #header=Authorization both set the credential".to_owned(),
        ));
    }
    Ok(())
}

/// The class of a socket that failed, in a sentence that never quotes the URL.
pub fn class(error: WsError) -> PeerError {
    match error {
        WsError::Status(401 | 403) => PeerError::Auth,
        WsError::Status(404 | 410) => PeerError::Declined(format!("{error}")),
        WsError::Status(429 | 503) => PeerError::Busy(format!("{error}")),
        WsError::Url(_) => PeerError::Unsupported(error.to_string()),
        WsError::TooLarge(_) | WsError::Protocol(_) => PeerError::Protocol(error.to_string()),
        _ => PeerError::Unreachable(error.to_string()),
    }
}

/// The address without its user and password, and the headers of the upgrade.
fn request_of(options: &PullOptions, raw: &str) -> Result<(String, WsOptions), PeerError> {
    let mut url = Url::parse(raw).map_err(|_| PeerError::Unsupported("the address is not a URL".to_owned()))?;
    let mut headers: Vec<(String, String)> = Vec::new();
    let own_authorization = options.headers.iter().any(|h| h.name.eq_ignore_ascii_case("authorization"));
    if let Some(token) = &options.token {
        headers.push(("Authorization".to_owned(), format!("Bearer {}", token.expose())));
    } else if !url.username().is_empty() && !own_authorization {
        let pair = format!("{}:{}", decoded(url.username()), decoded(url.password().unwrap_or_default()));
        let basic = base64::engine::general_purpose::STANDARD.encode(pair);
        headers.push(("Authorization".to_owned(), format!("Basic {basic}")));
    }
    headers.extend(options.headers.iter().map(|h| (h.name.clone(), h.value.clone())));
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let ws =
        WsOptions { connect_timeout: CONNECT_TIMEOUT, max_message: MAX_MESSAGE, verify: !options.insecure, headers };
    Ok((url.into(), ws))
}

/// A URL's percent-encoded user or password, as the text it stands for.
fn decoded(text: &str) -> String {
    String::from_utf8_lossy(&percent_encoding::percent_decode_str(text).collect::<Vec<u8>>()).into_owned()
}

async fn open(options: &PullOptions, raw: &str) -> Result<WebSocket, PeerError> {
    let (url, ws_options) = request_of(options, raw)?;
    let tls = Tls::new(Vec::new());
    let opened = match options.tls_pin {
        Some(pin) => ws::connect_pinned(&url, &ws_options, *pin.as_bytes(), &tls).await,
        None => ws::connect(&url, &ws_options, &tls).await,
    };
    opened.map_err(class)
}

/// The local candidates, counted and bounded.
struct Outgoing {
    candidates: LocalCandidates,
    offer: String,
    sent: usize,
    open: bool,
}

impl Outgoing {
    /// The next local candidate worth sending, or pending for ever once they
    /// are over or the bound is reached.
    async fn next(&mut self) -> Option<String> {
        loop {
            if !self.open || self.sent >= MAX_CANDIDATES {
                return std::future::pending().await;
            }
            match self.candidates.recv().await {
                None => self.open = false,
                Some(LocalCandidate::End) => {}
                Some(LocalCandidate::Line(line)) if self.offer.contains(&line) => {}
                Some(LocalCandidate::Line(line)) => {
                    self.sent += 1;
                    return Some(line);
                }
            }
        }
    }
}

async fn send(ws: &mut WebSocket, text: String) -> Result<(), PeerError> {
    match timeout(SEND_TIMEOUT, ws.send_text(text)).await {
        Ok(result) => result.map_err(class),
        Err(_) => Err(PeerError::Unreachable("the signalling socket did not take a message in time".to_owned())),
    }
}

/// What the exchange up to the answer made: the answer and the candidates the
/// server sent before it.
struct Answered {
    sdp: String,
    early: Vec<String>,
}

/// Waits for the answer, trickling this side's candidates meanwhile.
async fn answer(
    ws: &mut WebSocket,
    envelope: &dyn Envelope,
    outgoing: &mut Outgoing,
    stop: &CancellationToken,
    waits: Duration,
) -> Result<Answered, PeerError> {
    let deadline = Instant::now() + waits;
    let mut early = Vec::new();
    let mut note: Option<String> = None;
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => return Err(PeerError::Unreachable("the source was stopped".to_owned())),
            () = tokio::time::sleep_until(deadline) => {
                let said = note.map(|n| format!(" (the server said: {n})")).unwrap_or_default();
                return Err(PeerError::Unreachable(format!(
                    "the server gave no answer within {} s{said}", waits.as_secs().max(1)
                )));
            }
            line = outgoing.next() => {
                if let Some(line) = line {
                    send(ws, envelope.candidate(&line)).await?;
                }
            }
            message = ws.recv() => match message.map_err(class)? {
                None => return Err(PeerError::Unreachable("the server closed the socket before it answered".to_owned())),
                Some(WsMessage::Binary(_)) => {}
                Some(WsMessage::Text(text)) => match envelope.decode(&text) {
                    Ok(Incoming::Answer(sdp)) => return Ok(Answered { sdp, early }),
                    Ok(Incoming::Error(reason)) => return Err(envelope.error_class(&reason)),
                    Ok(Incoming::Candidate(Some(line))) if early.len() < MAX_CANDIDATES => early.push(line),
                    Ok(Incoming::Note(text)) => note = Some(text),
                    Ok(_) => {}
                    Err(DecodeError::EmptyAnswer) => {
                        return Err(PeerError::Protocol("the answer holds no SDP".to_owned()));
                    }
                    Err(DecodeError::NotMessage) => debug!("a frame that is no signalling message was ignored"),
                },
            },
        }
    }
}

/// After the answer: forwards candidates both ways until the peer connection
/// is up, has failed, the server says `error`, or the source is stopped; a
/// peer connection that came up keeps the socket `linger` longer; then closes
/// the socket.
async fn keep(
    mut ws: WebSocket,
    envelope: Arc<dyn Envelope>,
    mut outgoing: Outgoing,
    peer: Arc<dyn PeerSession>,
    stop: CancellationToken,
    failed: tokio::sync::watch::Sender<Option<PeerError>>,
    linger: Duration,
) {
    let mut connected = peer.connected();
    let mut up = false;
    let lingering = tokio::time::sleep(Duration::from_secs(365 * 24 * 3600));
    tokio::pin!(lingering);
    let mut taken = 0usize;
    let mut reading = true;
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            () = &mut lingering, if up => break,
            result = &mut connected, if !up => {
                if result.is_err() || linger.is_zero() {
                    break;
                }
                up = true;
                lingering.as_mut().reset(Instant::now() + linger);
            }
            line = outgoing.next(), if reading => {
                if let Some(line) = line
                    && send(&mut ws, envelope.candidate(&line)).await.is_err()
                {
                    reading = false;
                }
            }
            message = ws.recv(), if reading => match message {
                Ok(Some(WsMessage::Text(text))) => match envelope.decode(&text) {
                    Ok(Incoming::Candidate(Some(line))) if taken < MAX_CANDIDATES => {
                        taken += 1;
                        if let Err(error) = peer.remote_candidate(&line) {
                            debug!(%error, "a candidate of the server was not taken");
                        }
                    }
                    Ok(Incoming::Error(reason)) => {
                        let _ = failed.send(Some(envelope.error_class(&reason)));
                        break;
                    }
                    _ => {}
                },
                Ok(Some(WsMessage::Binary(_))) => {}
                // The server hung up: the peer connection decides from here on, as the
                // candidates already exchanged may be all it needs.
                Ok(None) | Err(_) => reading = false,
            },
        }
    }
    ws.close(CLOSE_GRACE).await;
}

/// How a dialect runs the exchange.
pub struct Exchange {
    /// The messages' envelope.
    pub envelope: Arc<dyn Envelope>,
    /// How long the answer is awaited (a test shortens it).
    pub waits: Duration,
    /// How long the socket stays once the peer connection is up.
    pub linger: Duration,
    /// Whether the source's ICE servers go in the offer (go2rtc's V2 form).
    pub servers_in_offer: bool,
}

/// The whole exchange: the session returned is signalled, not yet connected.
pub async fn establish(
    request: DialectRequest,
    connector: Arc<dyn PeerConnector>,
    exchange: Exchange,
) -> Result<Arc<dyn DialectSession>, PeerError> {
    let Exchange { envelope, waits, linger, servers_in_offer } = exchange;
    let DialectRequest { url, options, config, sink, cancel } = request;
    let stop = cancel.child_token();
    let mut ws = tokio::select! {
        biased;
        () = stop.cancelled() => return Err(PeerError::Unreachable("the source was stopped".to_owned())),
        opened = open(&options, &url) => opened?,
    };
    let session: Arc<dyn PeerSession> = Arc::from(connector.open(config, sink, cancel.child_token())?);
    let sdp = session.offer(&options.offer_media()).await?;
    let mut outgoing = Outgoing { candidates: session.local_candidates(), offer: sdp.clone(), sent: 0, open: true };
    let servers: &[oxrtc_core::IceServer] = if servers_in_offer { &options.ice_servers } else { &[] };
    let text = envelope.offer(&sdp, servers);
    let exchanged = async {
        send(&mut ws, text).await?;
        let answered = answer(&mut ws, envelope.as_ref(), &mut outgoing, &stop, waits).await?;
        session.accept_answer(&answered.sdp).await?;
        for line in answered.early.iter().take(MAX_CANDIDATES) {
            if let Err(error) = session.remote_candidate(line) {
                debug!(%error, "a candidate of the server was not taken");
            }
        }
        Ok::<(), PeerError>(())
    };
    if let Err(error) = exchanged.await {
        stop.cancel();
        ws.close(CLOSE_GRACE).await;
        return Err(error);
    }
    let (failed, failure) = tokio::sync::watch::channel(None);
    tokio::spawn(keep(ws, envelope, outgoing, session.clone(), stop.clone(), failed, linger));
    Ok(Arc::new(WsSession::new(Shared::new(session), stop, failure)) as Arc<dyn DialectSession>)
}
