//! The contract between the core and a WebRTC **client** engine
//! (`crates/webrtc/src/client`, F29-WEBRTCSRC's C-PEER, step WP1): a session
//! that PULLS media from a peer instead of serving one, fed into a
//! [`ProducerSink`] like any other [`crate::SourceDriver`].
//!
//! A [`PeerSession`] takes either role of the SDP exchange:
//!
//! - **offerer** ([`PeerSession::offer`] then [`PeerSession::accept_answer`]):
//!   this server starts the signalling (a WHEP pull, go2rtc's WebSocket
//!   dialect);
//! - **answerer** ([`PeerSession::accept_offer`]): the peer starts it (some
//!   vendor bridges send their offer first). The DTLS role follows str0m's
//!   own rule for who offered, not which side of this trait was called.
//!
//! This module does no network I/O: it only fixes the shape so the source
//! layer (F29's `whep` and `wsig` streams) and the other lanes building
//! WebRTC vendor bridges (F28) can code against one type before the engine
//! in `crates/webrtc/src/client` exists, through [`crate::peer_testing::FakePeer`]
//! (feature `testing`).

use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::authz::Secret;
use crate::channel::ProducerSink;
use crate::driver::{BoxFuture, SourceError};
use crate::media::{Codec, MediaKind};
use crate::talk::Talker;

/// Longest SDP a [`PeerSession`] offers or accepts.
pub const MAX_SDP_BYTES: usize = 64 * 1024;
/// Candidate lines accepted in one trickle message.
pub const MAX_CANDIDATES_PER_MESSAGE: usize = 16;
/// Candidate lines accepted over a whole session's life (admission by
/// address class against the signalling host is WP3's).
pub const MAX_CANDIDATES_PER_SESSION: usize = 64;
/// Pulled sessions a connector runs at once unless `webrtc.max_pull_sessions`
/// overrides it (F28's number, MediaMTX and go2rtc have no such cap at all).
pub const DEFAULT_MAX_PULL_SESSIONS: usize = 16;

/// One ICE or TURN server offered to a session (`webrtc.ice_servers`, or a
/// vendor's own list passed through [`PeerConfig`]). No public server is
/// added here: the owner's rule, kept by every caller of this type, not by
/// the type itself.
#[derive(Clone, PartialEq, Eq)]
pub struct IceServer {
    /// `stun:`, `stuns:`, `turn:`, `turns:` URLs naming the same server.
    pub urls: Vec<String>,
    /// TURN long-term username, when it needs one.
    pub username: Option<String>,
    /// TURN long-term credential.
    pub credential: Option<Secret>,
}

impl fmt::Debug for IceServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IceServer")
            .field("urls", &self.urls)
            .field("username", &self.username)
            .field("credential", &self.credential.as_ref().map(|_| "***"))
            .finish()
    }
}

impl IceServer {
    /// A server with no credentials (most STUN servers).
    pub fn new(urls: Vec<String>) -> Self {
        Self { urls, username: None, credential: None }
    }

    /// The same, with a long-term credential (TURN).
    #[must_use]
    pub fn with_credential(mut self, username: impl Into<String>, credential: Secret) -> Self {
        self.username = Some(username.into());
        self.credential = Some(credential);
        self
    }
}

/// Which candidates a session may use, as `#ice=` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IcePolicy {
    /// Host, server-reflexive and relayed: whatever connects.
    #[default]
    All,
    /// Relayed only (through a configured TURN server): the peer's own
    /// address is never dialled directly.
    Relay,
}

impl IcePolicy {
    /// Its name in a request or a fragment (`all`, `relay`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Relay => "relay",
        }
    }

    /// Reads `all` or `relay`.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "all" => Some(Self::All),
            "relay" => Some(Self::Relay),
            _ => None,
        }
    }
}

/// How long a pull's signalling and ICE may each take. The defaults are
/// MediaMTX's three (`whepSTUNGatherTimeout` 5 s, `whepHandshakeTimeout` 10
/// s, `whepTrackGatherTimeout` 2 s); go2rtc has none of the three. WP4 adds
/// `tcp_after`, when ICE-TCP is tried after UDP has not connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerTimeouts {
    /// How long gathering a server-reflexive candidate may take when an ICE
    /// server is configured, before the offer is sent regardless.
    pub stun_gather: Duration,
    /// How long ICE and DTLS may take to connect once signalling is done.
    pub handshake: Duration,
    /// How long tracks may take to be known from the negotiation before the
    /// session gives up waiting for the first packet (WP1's `declared()`
    /// stays `None`: the tracks come from the answer, not from this).
    pub tracks_gather: Duration,
    /// How long UDP may try before ICE-TCP active is attempted too (WP4).
    pub tcp_after: Duration,
}

impl Default for PeerTimeouts {
    fn default() -> Self {
        Self {
            stun_gather: Duration::from_secs(5),
            handshake: Duration::from_secs(10),
            tracks_gather: Duration::from_secs(2),
            tcp_after: Duration::from_secs(2),
        }
    }
}

/// Which local addresses a session may gather host candidates from
/// (`webrtc.pull_interfaces`, `pull_ips`, `pull_networks`, go2rtc's filter
/// vocabulary). Built as the smallest shape WP1 needs to compile against;
/// WP3 parses and enforces it, including admission of the PEER's candidates
/// by address class (SSRF and port-scan protection), which lives in the
/// engine, not here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddressFilters {
    /// Interface names a host candidate may come from; empty is every one.
    pub interfaces: Vec<String>,
    /// Specific local addresses allowed; empty is unrestricted.
    pub ips: Vec<IpAddr>,
    /// `udp4`, `udp6`, `tcp4`, `tcp6` or a CIDR, as go2rtc's `networks`
    /// writes them; empty is unrestricted.
    pub networks: Vec<String>,
    /// Whether a session may gather a loopback host candidate when
    /// `loopback` does not say. Set by the source's driver when the
    /// signalling host itself is loopback (D104): go2rtc cannot pull over
    /// loopback at all (measured 2026-12-01, its client API has no loopback
    /// filter and its producer retries forever); MediaMTX can.
    pub allow_loopback: bool,
    /// `webrtc.pull_loopback`: `Some` decides, `None` leaves it to
    /// `allow_loopback`.
    pub loopback: Option<bool>,
}

/// What a [`PeerConnector`] is given to open a session.
#[derive(Clone, Default)]
pub struct PeerConfig {
    /// Servers offered for reflexive and relayed candidates. Empty unless
    /// `webrtc.ice_servers` names one or a vendor dialect supplies its own:
    /// no public default (the owner's rule; go2rtc defaults to Cloudflare and
    /// Google STUN, oxrtc never does).
    pub ice_servers: Vec<IceServer>,
    /// Host, or relay only.
    pub ice_policy: IcePolicy,
    /// The timeouts of this pull.
    pub timeouts: PeerTimeouts,
    /// The UDP port range a session's socket is bound from (`webrtc.pull_udp_ports`); `None` is any free port.
    pub udp_ports: Option<(u16, u16)>,
    /// Which local addresses this session may use.
    pub address_filters: AddressFilters,
    /// The address the signalling went to: the class of the peer's
    /// candidates a session may dial is bounded by its own (a public peer
    /// cannot make this server probe a private address). `None` is unknown,
    /// treated as public, the strictest (F29 WP3, D-admission).
    pub signalling_ip: Option<IpAddr>,
    /// The signalling host's name when it is not an address: the session
    /// resolves it (5 s at most) when the peer's SDP arrives, if
    /// `signalling_ip` is still unknown then.
    pub signalling_name: Option<String>,
    /// `#candidates=any`: the peer's candidates are dialled whatever their
    /// class (never port 0, an unspecified or multicast address, a name, or
    /// the cloud metadata address).
    pub candidates_any: bool,
    /// Caps the bitrate str0m asks a sender to use (REMB/transport-cc), when
    /// the peer can be told; `None` leaves it to str0m's own estimate.
    pub max_bitrate: Option<u32>,
    /// The label of one data channel the offer opens (the `application`
    /// line): Home Assistant names one for the cameras that need it (Nest,
    /// Ring). The channel is opened and its messages are ignored.
    pub data_channel: Option<String>,
}

/// Which way a media line goes, from this session's point of view (an offer
/// pulling a camera is `RecvOnly` video and audio; WP5's go2rtc WebSocket
/// dialect adds a `SendOnly` audio line).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerDirection {
    /// We receive only.
    RecvOnly,
    /// We send only (a talk-back line).
    SendOnly,
    /// Both (not used by a pull today; fixed for completeness and for a
    /// future loopback or relay role).
    SendRecv,
}

/// One media line [`PeerSession::offer`] is asked for, in the core's codec
/// order ([`crate::want::PREFERENCE`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerMedia {
    /// Video or audio.
    pub kind: MediaKind,
    /// Which way it goes.
    pub direction: PeerDirection,
    /// Codecs offered for this line, most preferred first; the core carries
    /// only [`Codec::ALL`], so a remote that answers something else is
    /// [`PeerError::Declined`].
    pub codecs: Vec<Codec>,
}

impl PeerMedia {
    /// A `RecvOnly` line of `codecs`.
    pub fn recv(kind: MediaKind, codecs: Vec<Codec>) -> Self {
        Self { kind, direction: PeerDirection::RecvOnly, codecs }
    }
}

/// Why opening or running a [`PeerSession`] failed. Classes map one to one
/// onto [`SourceError`] ([`Self::into_source_error`]), the whep and wsig
/// source drivers' own error, so a pulled session fails exactly like an RTSP
/// or HTTP one: the same backoff, the same retry cadence.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PeerError {
    /// The peer could not be reached (no answer, DNS, TCP/UDP refused, ICE
    /// never connected within [`PeerTimeouts::handshake`]).
    #[error("unreachable: {0}")]
    Unreachable(String),
    /// The peer refused our credentials (signalling 401/403, a wrong bearer
    /// token or password).
    #[error("authentication refused")]
    Auth,
    /// The peer turned the request down with a client error that will not
    /// change on its own (signalling 404, no such stream; an answer with no
    /// codec in common, go2rtc's own words for that: `codecs not matched:
    /// video:H264 => video:VP8`).
    #[error("declined: {0}")]
    Declined(String),
    /// The peer is up but rations its sessions or asks to be asked less
    /// often (signalling 429/503, or this connector's own
    /// [`DEFAULT_MAX_PULL_SESSIONS`] reached: freeing up is likely, so it is
    /// classed the same as the peer's own rationing, never
    /// [`PeerError::Unsupported`]).
    #[error("busy: {0}")]
    Busy(String),
    /// The peer spoke SDP or ICE wrongly (malformed answer, a payload type
    /// claimed twice, a fingerprint algorithm we do not carry).
    #[error("protocol error: {0}")]
    Protocol(String),
    /// What was asked is not something this build can do; retrying will not
    /// help (a codec the core does not carry before WP8, a dialect not yet
    /// registered).
    #[error("unsupported: {0}")]
    Unsupported(String),
}

impl PeerError {
    /// The one place a [`PeerError`] becomes the whep/wsig drivers'
    /// [`SourceError`], so every pull fails like any other source.
    pub fn into_source_error(self) -> SourceError {
        match self {
            Self::Unreachable(m) => SourceError::Unreachable(m),
            Self::Auth => SourceError::Auth,
            Self::Declined(m) => SourceError::Declined(m),
            Self::Busy(m) => SourceError::Busy(m),
            Self::Protocol(m) => SourceError::Protocol(m),
            Self::Unsupported(m) => SourceError::Unsupported(m),
        }
    }
}

impl From<PeerError> for SourceError {
    fn from(error: PeerError) -> Self {
        error.into_source_error()
    }
}

/// One local candidate line [`PeerSession::local_candidates`] yields, or the
/// end of gathering: a peer whose signalling waits for a complete offer
/// instead of trickle (go2rtc) drains the stream to [`Self::End`] before
/// sending anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalCandidate {
    /// One ICE candidate line, without the leading `a=`.
    Line(String),
    /// No more are coming (this gathering pass; WP3's trickle may still add
    /// server-reflexive or relayed ones found later on the same channel).
    End,
}

/// [`PeerSession::local_candidates`]'s stream: bounded by the channel itself
/// at [`MAX_CANDIDATES_PER_SESSION`].
pub type LocalCandidates = mpsc::Receiver<LocalCandidate>;

/// A text or binary message on a [`PeerDataChannel`] (WP5: Tuya's HEVC
/// control, Nest's signalling extras).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataChannelMessage {
    /// A UTF-8 message.
    Text(String),
    /// Raw bytes.
    Binary(Vec<u8>),
}

/// The one optional data channel a [`PeerSession`] may negotiate. Bounded
/// (1 MiB a message, WP1's limit; WP5 adds the per-channel queue).
pub trait PeerDataChannel: Send + Sync + 'static {
    /// The label it was opened or negotiated with.
    fn label(&self) -> &str;

    /// Sends one message. Refused once the session has ended.
    fn send(&self, message: DataChannelMessage) -> Result<(), PeerError>;
}

/// What a session has carried so far, read without I/O (WP2 fills in the
/// per-track counters this only has room for; C-DETAIL, [`crate::SourceDetail`],
/// is how the whep driver turns this into a listed source's detail).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerStats {
    /// Candidates of the peer this session did not take (a class more
    /// internal than the signalling host's, a name, port 0, past the bound).
    pub candidates_refused: u64,
    /// The selected pair's remote address, once ICE has one.
    pub peer: Option<String>,
    /// How the selected pair is carried (`udp`, `tcp`, `relay`).
    pub transport: Option<String>,
    /// Media packets received.
    pub packets: u64,
    /// Media bytes received.
    pub bytes: u64,
    /// Packets the peer's sequence numbers show as missing.
    pub lost: u64,
    /// `PLI` requests this session has sent.
    pub pli_sent: u64,
    /// `FIR` requests this session has sent.
    pub fir_sent: u64,
    /// `NACK` requests this session has sent.
    pub nack_sent: u64,
    /// The interarrival jitter, in milliseconds, when str0m reports one.
    pub jitter_ms: u64,
    /// The round-trip time to the peer, in milliseconds, when a sender
    /// report lets it be measured.
    pub rtt_ms: u64,
    /// The media bitrate received over the last second or so, in bits per
    /// second.
    pub bitrate_bps: u64,
}

/// A running pull session: either role of the SDP exchange, one engine
/// underneath (one `Rtc`, one UDP socket, one task once
/// [`PeerConnector::open`] returns it). A method is called at most once
/// except where noted; calling it twice is a logic error the engine may
/// refuse rather than panic on (network input is validated at the SDP and
/// candidate parsers, not here).
pub trait PeerSession: Send + Sync + 'static {
    /// Starts signalling as the **offerer**: an SDP offer for `media`, in
    /// the given order. Never called together with [`Self::accept_offer`].
    fn offer(&self, media: &[PeerMedia]) -> BoxFuture<'static, Result<String, PeerError>>;

    /// Starts signalling as the **answerer**: `sdp` is the peer's offer,
    /// returns this session's answer. Never called together with
    /// [`Self::offer`].
    fn accept_offer(&self, sdp: &str) -> BoxFuture<'static, Result<String, PeerError>>;

    /// The peer's answer to [`Self::offer`].
    fn accept_answer(&self, sdp: &str) -> BoxFuture<'static, Result<(), PeerError>>;

    /// One trickled candidate line from the peer (no leading `a=`).
    fn remote_candidate(&self, line: &str) -> Result<(), PeerError>;

    /// This session's own candidates, as gathered: a signalling that
    /// trickles (WHEP's `PATCH`) forwards each line as it comes; one that
    /// waits for a complete offer (go2rtc) drains it to [`LocalCandidate::End`]
    /// first.
    fn local_candidates(&self) -> LocalCandidates;

    /// Resolves once ICE and DTLS are both up, or the session has already
    /// failed. Safe to await more than once (every waiter sees the same
    /// outcome).
    fn connected(&self) -> BoxFuture<'static, Result<(), PeerError>>;

    /// Resolves with the reason once the session is over, whether it never
    /// connected or dropped after it (ICE lost, the peer's close, the
    /// handshake timeout): the source driver returns it from `run`, so a
    /// pulled source is retried like any other. Safe to await more than
    /// once.
    fn ended(&self) -> BoxFuture<'static, PeerError>;

    /// This session's speaker, when the negotiation carried a `SendOnly`
    /// audio line (WP5): reached exactly like
    /// [`crate::SourceDriver::talker`], never through the pull itself.
    fn audio_out(&self) -> Option<Arc<dyn Talker>>;

    /// The one data channel this session negotiated, if any (WP5).
    fn data_channel(&self) -> Option<Arc<dyn PeerDataChannel>>;

    /// A snapshot of what this session has carried so far.
    fn stats(&self) -> PeerStats;
}

/// Builds [`PeerSession`]s, enforcing whatever this connector's own cap on
/// concurrent sessions is ([`DEFAULT_MAX_PULL_SESSIONS`] unless configured
/// otherwise): a session counts against it until it is dropped (the engine's
/// own `Drop`, never this trait), so a session that ends frees its place at
/// once, never after a sweep.
pub trait PeerConnector: Send + Sync + 'static {
    /// Reserves a place among this connector's sessions and builds one bound
    /// to its own socket, ready for signalling. [`PeerError::Busy`] once the
    /// cap is reached, naming it. No further network I/O: the actual
    /// connecting happens in [`PeerSession::offer`] or
    /// [`PeerSession::accept_offer`].
    fn open(
        &self,
        config: PeerConfig,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> Result<Box<dyn PeerSession>, PeerError>;
}

#[cfg(test)]
#[path = "peer_tests.rs"]
mod tests;
