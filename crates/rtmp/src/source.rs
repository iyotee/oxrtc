//! The pull source of `rtmp://`, `rtmps://` and `rtmpx://` (CLI3): the one
//! place of this crate with a socket and a clock. It dials the camera or
//! server, asks to play, and feeds the FLV tags that come to a
//! [`TagDemuxer`].
//!
//! A `connect` the server rejects with an Adobe or Limelight challenge is
//! answered on a new connection, twice at most ([`crate::challenge`]). Why a
//! run ends says how it is tried again: a stream the server does not have is
//! declined, refused credentials are [`SourceError::Auth`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::{Buf, BytesMut};
use oxrtc_core::{
    BoxFuture, CancellationToken, FactoryCtx, ProducerSink, SourceDetail, SourceDriver, SourceError, SourceFactory,
    SourceSpec, SpecError, spec::redact,
};
use oxrtc_flv::{Limits, TagDemuxer};
use oxrtc_net::Tls;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tracing::debug;

use crate::challenge::{Credentials, Rejection, client_challenge, parse_rejection, with_query};
use crate::chunk::{ChunkLimits, ChunkReader, ChunkWriter, OUR_CHUNK_SIZE};
use crate::client_tls::TlsPolicy;
use crate::handshake::ClientHandshake;
use crate::message::Message;
use crate::session::{ClientAction, ClientConfig, ClientEvent, ClientSession};
use crate::url::RtmpUrl;

/// How long a dial or a TLS handshake may take.
const DIAL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a write may wait for a server that stopped reading.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// What the server is told to buffer for this player: FFmpeg's 3 s.
const BUFFER_MS: u32 = 3000;
/// The answers to authentication challenges of one run: who, then the proof.
const MAX_ANSWERS: usize = 2;
/// The Enhanced RTMP codecs the FLV reader takes.
const FOUR_CC: [&str; 2] = ["avc1", "hvc1"];
/// How long a server that said only its chunk size has to answer a `connect`
/// before it is asked again without the codec list
/// ([`ClientSession::connect_unread`]).
const UNREAD_WAIT: Duration = Duration::from_millis(150);
/// Bytes asked of the socket at a time.
const READ_SIZE: usize = 64 * 1024;

/// A socket, with TLS over it or not.
trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// Builds the sources of `rtmp://`, `rtmps://` and `rtmpx://`.
#[derive(Debug)]
pub struct RtmpFactory {
    tls: Arc<Tls>,
}

impl RtmpFactory {
    /// A factory whose `rtmps://` sources trust the system's roots and
    /// `extra_roots` (DER certificates).
    #[must_use]
    pub fn new(extra_roots: Vec<Vec<u8>>) -> Self {
        Self { tls: Arc::new(Tls::new(extra_roots)) }
    }
}

impl SourceFactory for RtmpFactory {
    fn schemes(&self) -> &[&'static str] {
        &["rtmp", "rtmps", "rtmpx"]
    }

    fn build(&self, spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let url = RtmpUrl::parse(spec.expose())?;
        let policy = url.tls_policy()?;
        let stall = match spec.fragment("timeout") {
            Some(_) => Some(url.timeout(DIAL_TIMEOUT)?),
            None => None,
        };
        let tls = self.tls.clone();
        let (plain, detail) = (AtomicBool::new(false), Mutex::new(None));
        Ok(Arc::new(RtmpSource { url, policy, tls, stall, plain, detail }))
    }
}

struct RtmpSource {
    url: RtmpUrl,
    policy: Option<TlsPolicy>,
    tls: Arc<Tls>,
    stall: Option<Duration>,
    /// The server could not read a `connect` with a codec list: the next
    /// ones go without.
    plain: AtomicBool,
    detail: Mutex<Option<SourceDetail>>,
}

/// How one connection ended, when it was not by an error.
enum Outcome {
    /// The `connect` was rejected, with this description.
    Rejected(String),
    /// The source was cancelled.
    Cancelled,
}

/// One connection's state on the wire.
struct Link {
    io: Box<dyn Io>,
    writer: ChunkWriter,
    out: Vec<u8>,
}

impl Link {
    async fn flush(&mut self) -> Result<(), SourceError> {
        if self.out.is_empty() {
            return Ok(());
        }
        let write = async {
            self.io.write_all(&self.out).await?;
            self.io.flush().await
        };
        match tokio::time::timeout(WRITE_TIMEOUT, write).await {
            Ok(Ok(())) => {
                self.out.clear();
                Ok(())
            }
            Ok(Err(e)) => Err(SourceError::Unreachable(format!("writing: {e}"))),
            Err(_) => Err(SourceError::Unreachable("the server stopped reading".to_owned())),
        }
    }

    fn queue(&mut self, message: &Message) -> Result<(), SourceError> {
        self.writer.write(message, &mut self.out).map_err(|e| SourceError::Protocol(e.to_string()))
    }

    /// Reads what has come into `input`; 0 is the end of the connection.
    async fn read(&mut self, input: &mut BytesMut) -> Result<usize, SourceError> {
        input.reserve(READ_SIZE);
        self.io.read_buf(input).await.map_err(|e| SourceError::Unreachable(format!("reading: {e}")))
    }
}

fn closed(while_doing: &str) -> SourceError {
    SourceError::Unreachable(format!("the server closed the connection {while_doing}"))
}

impl RtmpSource {
    /// A server's text for an error: no key and no credential in it.
    fn clean(&self, text: &str) -> String {
        let key = self.url.key();
        let text = if key.is_empty() { text.to_owned() } else { text.replace(key, "***") };
        redact(&text)
    }

    fn set_detail(&self, detail: Option<SourceDetail>) {
        *self.detail.lock().unwrap_or_else(PoisonError::into_inner) = detail;
    }

    async fn dial(&self) -> Result<(Box<dyn Io>, Option<String>), SourceError> {
        let host = self.url.host();
        let tcp = oxrtc_net::connect(host, self.url.port(), DIAL_TIMEOUT).await.map_err(SourceError::Unreachable)?;
        let peer = tcp.peer_addr().ok().map(|a| a.to_string());
        // A small message (an acknowledgement, a ping answer) is not held back.
        let _ = tcp.set_nodelay(true);
        let io: Box<dyn Io> = match self.policy {
            None => Box::new(tcp),
            Some(policy) => {
                let secured = match policy.pin() {
                    Some(pin) => self.tls.handshake_pinned(host, *pin.as_bytes(), tcp, DIAL_TIMEOUT).await,
                    None => self.tls.handshake(host, policy.verify(), tcp, DIAL_TIMEOUT).await,
                };
                Box::new(secured.map_err(SourceError::Unreachable)?)
            }
        };
        Ok((io, peer))
    }

    /// The RTMP handshake; `input` is left with what came after it.
    async fn greet(link: &mut Link, input: &mut BytesMut) -> Result<(), SourceError> {
        let failed = |e: crate::handshake::HandshakeError| SourceError::Protocol(e.to_string());
        let mut handshake = ClientHandshake::plain(0, &mut link.out).map_err(failed)?;
        link.flush().await?;
        while !handshake.is_done() {
            if link.read(input).await? == 0 {
                return Err(closed("during the handshake"));
            }
            let used = handshake.advance(input, &mut link.out).map_err(failed)?;
            input.advance(used);
            link.flush().await?;
        }
        Ok(())
    }

    /// One connection, its `connect` naming `app` and `tc_url`.
    async fn session(
        &self,
        sink: &ProducerSink,
        app: &str,
        tc_url: &str,
        cancel: &CancellationToken,
    ) -> Result<Outcome, SourceError> {
        let (io, peer) = self.dial().await?;
        let mut link = Link { io, writer: ChunkWriter::default(), out: Vec::new() };
        let mut input = BytesMut::new();
        Self::greet(&mut link, &mut input).await?;
        let protocol = if self.policy.is_some() { "rtmps+tcp" } else { "rtmp+tcp" };
        let mut detail = SourceDetail {
            peer,
            protocol: Some(protocol.to_owned()),
            transport: Some("tcp".to_owned()),
            ..SourceDetail::default()
        };
        self.set_detail(Some(detail.clone()));

        let mut session = ClientSession::new(ClientConfig {
            app: app.to_owned(),
            tc_url: tc_url.to_owned(),
            flash_ver: self.url.flash_ver().to_owned(),
            swf_url: self.url.swf_url().map(str::to_owned),
            page_url: self.url.page_url().map(str::to_owned),
            stream: self.url.play_path().to_owned(),
            four_cc: if self.plain.load(Ordering::Relaxed) {
                Vec::new()
            } else {
                FOUR_CC.iter().map(|c| (*c).to_owned()).collect()
            },
            buffer_ms: BUFFER_MS,
        });
        let max = sink.max_frame_bytes().saturating_add(1024);
        let limits = ChunkLimits { max_message: max, max_partial_bytes: max.saturating_mul(2), ..Default::default() };
        let mut reader = ChunkReader::new(limits);
        let mut demuxer = TagDemuxer::new(Limits { max_tag_bytes: max, ..Limits::default() });
        link.writer.set_chunk_size(OUR_CHUNK_SIZE, &mut link.out).map_err(|e| SourceError::Protocol(e.to_string()))?;
        link.queue(&session.connect())?;
        link.flush().await?;

        let (mut actions, mut events) = (Vec::new(), Vec::new());
        let mut media = false;
        let mut unread_since = None;
        loop {
            while let Some(message) = reader.read(&mut input).map_err(|e| SourceError::Protocol(e.to_string()))? {
                session.on_message(&message, &mut actions);
                for action in actions.drain(..) {
                    match action {
                        ClientAction::Send(message) => link.queue(&message)?,
                        ClientAction::Event(ClientEvent::Media { tag, timestamp, payload }) => {
                            media = true;
                            detail.packets += 1;
                            demuxer
                                .push_tag(Instant::now(), tag, timestamp, payload, &mut events)
                                .map_err(|e| SourceError::Protocol(e.to_string()))?;
                        }
                        ClientAction::Event(ClientEvent::Connected | ClientEvent::Playing) => {}
                        ClientAction::Event(ClientEvent::Rejected(why)) => return Ok(Outcome::Rejected(why)),
                        ClientAction::Event(ClientEvent::Refused(why)) => {
                            return Err(SourceError::Declined(self.clean(&why)));
                        }
                        ClientAction::Event(ClientEvent::Failed(why)) => {
                            return Err(SourceError::Protocol(self.clean(&why)));
                        }
                        ClientAction::Event(ClientEvent::Ended) => {
                            publish(&mut events, sink)?;
                            return Err(SourceError::Ended);
                        }
                    }
                }
                publish(&mut events, sink)?;
            }
            link.flush().await?;
            self.set_detail(Some(detail.clone()));
            // The second track is waited for only so long, and so is the
            // answer of a server that may not have read the `connect`.
            unread_since = session.connect_unread().then(|| *unread_since.get_or_insert_with(Instant::now));
            let unread = unread_since.map(|since| since + UNREAD_WAIT);
            let wake = unread.or_else(|| demuxer.deadline());
            let timer = async {
                match wake {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            };
            let read = tokio::select! {
                () = cancel.cancelled() => return Ok(Outcome::Cancelled),
                () = timer => None,
                read = link.read(&mut input) => Some(read?),
            };
            match read {
                None if unread.is_some() => {
                    debug!(source = %self.url.redacted(), "connect unread, sent again without the codec list");
                    self.plain.store(true, Ordering::Relaxed);
                    link.queue(&session.connect_without_codecs())?;
                }
                None => {
                    demuxer
                        .tick(Instant::now(), &mut events)
                        .map_err(|e| SourceError::Protocol(e.to_string()))?;
                    publish(&mut events, sink)?;
                }
                Some(0) if media => return Err(SourceError::Ended),
                // go2rtc 1.9.15 and MediaMTX 1.21.3 say a stream they do not
                // have by closing, without a status.
                Some(0) if session.asked_to_play() => {
                    let why = "the server closed the connection at play, as for a stream it does not have";
                    return Err(SourceError::Declined(why.to_owned()));
                }
                Some(0) => return Err(closed("during connect")),
                Some(bytes) => {
                    if let Some(ack) = session.received(bytes) {
                        link.queue(&ack)?;
                    }
                }
            }
        }
    }

    /// The application and `tcUrl` of the next `connect`, after a rejection.
    fn answer(&self, description: &str, answered: usize) -> Result<(String, String), SourceError> {
        match parse_rejection(description) {
            Rejection::NeedAuth(challenge) if answered < MAX_ANSWERS => {
                let (Some(user), Some(password)) = (self.url.user(), self.url.password()) else {
                    return Err(SourceError::Auth);
                };
                let who = Credentials { user, password, app: self.url.app(), publishing: false };
                let nonce = client_challenge().map_err(|e| SourceError::Unsupported(e.to_string()))?;
                let query = challenge.answer(&who, &nonce).map_err(|_| SourceError::Auth)?;
                Ok((with_query(self.url.app(), &query), with_query(&self.url.tc_url(), &query)))
            }
            Rejection::NeedAuth(_) | Rejection::Failed(_) => Err(SourceError::Auth),
            Rejection::Unsupported => {
                Err(SourceError::Declined(format!("connect rejected: {}", self.clean(description))))
            }
        }
    }

    async fn pull(&self, sink: ProducerSink, cancel: CancellationToken) -> Result<(), SourceError> {
        let (mut app, mut tc_url) = (self.url.app().to_owned(), self.url.tc_url());
        let mut answered = 0;
        loop {
            match self.session(&sink, &app, &tc_url, &cancel).await? {
                Outcome::Cancelled => return Ok(()),
                Outcome::Rejected(description) => {
                    debug!(source = %self.url.redacted(), "connect rejected");
                    (app, tc_url) = self.answer(&description, answered)?;
                    answered += 1;
                }
            }
        }
    }
}

fn publish(events: &mut Vec<oxrtc_flv::Event>, sink: &ProducerSink) -> Result<(), SourceError> {
    oxrtc_flv::publish::publish(events, sink).map(|_| ()).map_err(|e| SourceError::Refused(e.to_string()))
}

impl SourceDriver for RtmpSource {
    fn stall_timeout(&self) -> Option<Duration> {
        self.stall
    }

    fn cheap_attempts(&self) -> bool {
        true
    }

    fn detail(&self) -> Option<SourceDetail> {
        self.detail.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            let ended = self.pull(sink, cancel).await;
            self.set_detail(None);
            ended
        })
    }
}
