//! One camera session: DESCRIBE, SETUP (video first), PLAY, then frames into
//! the core until the camera fails, stalls, or the run is cancelled.

use std::future::Future;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::StreamExt;
use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, Frame, MediaFilter, MediaKind, ProducerSink, PublishError, Refusals,
    SourceDetail, SourceDriver, SourceError, TrackInfo, UdpDetail,
};
use oxrtc_depacketize::TrackDepacketizer;
use oxrtc_net::Tls;
use retina::client::{
    Connector, InitialTimestampPolicy, PacketItem, PlayOptions, Playing, ReceiverReportPolicy, ReorderOptions, Session,
    SessionGroup, SessionIdPolicy, SessionOptions, SetupOptions, Stream, TeardownPolicy, Transport,
    UdpTransportOptions,
};
use tracing::{debug, warn};

use crate::auto::First;
use crate::codec::{classify_error, depacketizer_of, stream_codec, track_of};
use crate::options::{ClientTransport, Transport as Carry};
use crate::stale::{MAX_STALE_WAIT, StaleWait};
use crate::talk::RtspTalker;
use crate::talk_gate::AuthGate;
use crate::target::CameraTarget;
use crate::tls::TlsConnector;
use crate::transport::{AutoPolicy, HEALTHY_AFTER, Wire};
use crate::tunnel::TunnelConnector;
use oxrtc_depacketize::Jitter;

/// Largest RTSP response (head and body) read from a camera. A DESCRIBE
/// answer is a few KiB; anything this large is not a camera talking.
pub const MAX_RTSP_MESSAGE_BYTES: usize = 256 * 1024;

/// The track whose frames keep a session alive: the first one set up, which
/// is the video track whenever the camera has one.
const PRIMARY_TRACK: u8 = 0;

/// One set-up stream of the camera, and what turns its RTP packets into frames.
pub(crate) struct Lane {
    /// The stream's index in retina's session.
    stream: usize,
    codec: Codec,
    depacketizer: TrackDepacketizer,
    /// The interarrival jitter of this stream's packets.
    jitter: Jitter,
}

/// A session that is playing: what `connect` hands to the loop that reads it.
pub(crate) struct Opened {
    pub(crate) playing: Session<Playing>,
    pub(crate) lanes: Vec<Lane>,
    /// How its media is carried.
    pub(crate) wire: Wire,
    /// Why that is not how the source began, when it is not (F13C3).
    pub(crate) fallback: Option<String>,
}

/// What a session says of itself while it plays (`SourceDriver::detail`).
struct Live {
    peer: SocketAddr,
    wire: Wire,
    fallback: Option<String>,
}

/// The statuses a camera answers to a UDP SETUP it will not do: unsupported
/// transport (RFC 2326's, the one MediaMTX switches on, measured), and the
/// bad request and not acceptable that cameras that only know TCP answer.
const UDP_REFUSALS: [u16; 3] = [400, 406, 461];

/// The jitter of the session, in microseconds: the mean of the streams that
/// have a figure (MediaMTX's `inboundRTPPacketsJitter` is the mean of its
/// media's), zero while none has.
fn mean_jitter_micros(lanes: &[Lane]) -> u64 {
    let (sum, count) = lanes
        .iter()
        .filter(|lane| lane.jitter.measured())
        .fold((0_u64, 0_u64), |(sum, count), lane| (sum.saturating_add(lane.jitter.micros()), count + 1));
    sum.checked_div(count).unwrap_or(0)
}

/// How often the lost packets are said in the log, at most (MediaMTX says
/// them as they are counted; a camera that drops many would fill the log).
const LOST_LOG_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

/// How many packets pass between two reads of the UDP counters.
const UDP_STATS_EVERY: u64 = 32;

/// Runs one camera.
pub(crate) struct RtspDriver {
    pub(crate) target: Arc<CameraTarget>,
    /// The source, redacted: what the logs name.
    pub(crate) label: String,
    /// What this source has learned of whether UDP works to its camera: used
    /// by `auto` only (F13C3).
    pub(crate) policy: AutoPolicy,
    user_agent: String,
    /// Tracks this source's torn-down sessions across reconnections.
    group: Arc<SessionGroup>,
    /// How an `rtsps` source reaches its camera; none for plain `rtsp`.
    connector: Option<Arc<dyn Connector>>,
    /// The refused logins of this camera, for this session and the speaker's.
    gate: Arc<AuthGate>,
    /// The camera's speaker (F12A3); none for a source that says `#backchannel=0`.
    talker: Option<Arc<RtspTalker>>,
    /// Whether the unchecked certificate has been said already.
    said_unverified: AtomicBool,
    /// What this camera has shown of its TEARDOWN: how long to wait for it.
    stale_wait: StaleWait,
    /// What the session that plays says of itself (`SourceDriver::detail`).
    live: Mutex<Option<Live>>,
    /// RTP packets received, the ones its sequence numbers say were lost, and
    /// the RTCP packets, on the current session.
    packets: AtomicU64,
    lost: AtomicU64,
    rtcp: AtomicU64,
    /// The interarrival jitter of the current session, in microseconds.
    jitter_us: AtomicU64,
    /// What the reorder buffer of a UDP session has counted (F13C2).
    reordered: AtomicU64,
    duplicate: AtomicU64,
    late: AtomicU64,
    dropped: AtomicU64,
}

/// How a source reaches its camera when retina's own TCP is not it: TLS for
/// `rtsps`, a tunnel for `rtsp+ws` and its kin (over TLS when it says so).
fn connector(target: &CameraTarget, tls: Arc<Tls>, user_agent: &str) -> Option<Arc<dyn Connector>> {
    let secure = |port| Arc::new(TlsConnector::new(tls, target.verify, target.pin, target.stall_timeout, port));
    match &target.tunnel {
        Some(tunnel) => {
            let secure = tunnel.tls.then(|| secure(tunnel.port));
            Some(Arc::new(TunnelConnector::new(tunnel.clone(), secure, user_agent.to_owned(), target.stall_timeout)))
        }
        None => target.tls.then(|| secure(target.tls_port) as Arc<dyn Connector>),
    }
}

/// Clears what a session said of itself when it ends, however it ends.
struct Said<'a>(&'a RtspDriver);

impl Drop for Said<'_> {
    fn drop(&mut self) {
        *self.0.live.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Waits, as long as the camera has shown it is worth, for the TEARDOWN of the
/// session the source's `group` still holds (see `stale.rs`). Whether the wait
/// was shorter than the longest one, so that a refusal that follows can take
/// the full wait back.
pub(crate) async fn settle(label: &str, group: &SessionGroup, stale_wait: &StaleWait) -> bool {
    let stale = group.stale_sessions();
    if stale.num_sessions == 0 {
        return false;
    }
    let budget = stale_wait.budget();
    let shortened = budget < MAX_STALE_WAIT;
    // A silent camera is not waited for: its old session ends with
    // its connection, and the wait would only delay the first picture.
    if !budget.is_zero() {
        let settled = tokio::time::timeout(budget, group.await_stale_sessions(&stale)).await.is_ok();
        stale_wait.waited(settled);
        if !settled {
            debug!(source = %label, "previous session not torn down yet; connecting anyway");
        }
    }
    shortened
}

/// What every session of a source is opened with, the reading one and the
/// speaker's: the credentials, the local address, the user agent, the group
/// that tracks its TEARDOWNs.
pub(crate) fn common_options(
    target: &CameraTarget,
    user_agent: &str,
    group: &Arc<SessionGroup>,
    wire: Wire,
) -> SessionOptions {
    SessionOptions::default()
        .creds(target.creds.clone())
        .bind(target.bind)
        // Over UDP the camera paces and adapts by what it is told of the
        // loss and the jitter; over TCP nobody asks for reports.
        .receiver_reports(if wire == Wire::Udp { ReceiverReportPolicy::Always } else { ReceiverReportPolicy::Default })
        .user_agent(user_agent.to_owned())
        .session_group(group.clone())
        .teardown(TeardownPolicy::Auto)
        // Some cameras answer each SETUP with a different session id.
        .session_id(SessionIdPolicy::UseFirst)
        .max_message_size(MAX_RTSP_MESSAGE_BYTES)
}

impl RtspDriver {
    pub(crate) fn new(target: CameraTarget, label: String, user_agent: String, tls: Arc<Tls>) -> Self {
        let connector = connector(&target, tls, &user_agent);
        let target = Arc::new(target);
        let gate = Arc::new(AuthGate::default());
        let talker = target.talk.enabled.then(|| {
            Arc::new(RtspTalker::new(
                target.clone(),
                label.clone(),
                user_agent.clone(),
                connector.clone(),
                gate.clone(),
            ))
        });
        Self {
            target,
            label,
            policy: AutoPolicy::default(),
            user_agent,
            group: Arc::new(SessionGroup::default()),
            connector,
            gate,
            talker,
            said_unverified: AtomicBool::new(false),
            stale_wait: StaleWait::default(),
            live: Mutex::new(None),
            packets: AtomicU64::new(0),
            lost: AtomicU64::new(0),
            rtcp: AtomicU64::new(0),
            jitter_us: AtomicU64::new(0),
            reordered: AtomicU64::new(0),
            duplicate: AtomicU64::new(0),
            late: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
        }
    }

    /// How every attempt of this source is carried when its transport says;
    /// none for `auto`, which chooses attempt by attempt.
    pub(crate) fn fixed(&self) -> Option<Wire> {
        match self.target.transport {
            Carry::Rtp(ClientTransport::Auto) => None,
            Carry::Rtp(ClientTransport::Udp) => Some(Wire::Udp),
            _ => Some(Wire::Tcp),
        }
    }

    /// SETUP's transport for an attempt: TCP interleaved, or UDP unicast
    /// with the ports, buffer and reorder window the file says.
    fn setup_transport(&self, wire: Wire) -> Transport {
        if wire == Wire::Tcp {
            return Transport::default();
        }
        let udp = self.target.udp;
        let mut options = UdpTransportOptions::default()
            .port_range(udp.ports.0..=udp.ports.1)
            .any_port(self.target.any_port)
            .reorder(ReorderOptions {
                window: std::time::Duration::from_millis(u64::from(udp.reorder_ms)),
                ..ReorderOptions::default()
            });
        if udp.read_buffer_kib > 0 {
            options = options.recv_buffer(usize::try_from(udp.read_buffer_kib).unwrap_or(0).saturating_mul(1024));
        }
        Transport::Udp(options)
    }

    /// Takes the reorder buffer's counters from the session.
    fn note_udp(&self, playing: &Session<Playing>) {
        let stats = playing.udp_stats();
        self.reordered.store(stats.reordered, Ordering::Relaxed);
        self.duplicate.store(stats.duplicate, Ordering::Relaxed);
        self.late.store(stats.late, Ordering::Relaxed);
        self.dropped.store(stats.foreign.saturating_add(stats.stranger), Ordering::Relaxed);
    }

    /// A session is playing with the camera at `peer`: counted from zero.
    fn begin(&self, peer: Option<SocketAddr>, wire: Wire, fallback: Option<String>) -> Said<'_> {
        self.packets.store(0, Ordering::Relaxed);
        self.lost.store(0, Ordering::Relaxed);
        self.rtcp.store(0, Ordering::Relaxed);
        self.jitter_us.store(0, Ordering::Relaxed);
        for counter in [&self.reordered, &self.duplicate, &self.late, &self.dropped] {
            counter.store(0, Ordering::Relaxed);
        }
        *self.live.lock().unwrap_or_else(PoisonError::into_inner) = peer.map(|peer| Live { peer, wire, fallback });
        Said(self)
    }

    fn session_options(&self, wire: Wire) -> SessionOptions {
        let options = self.base_options(wire);
        match &self.connector {
            Some(connector) => options.connector(connector.clone()),
            None => options,
        }
    }

    fn base_options(&self, wire: Wire) -> SessionOptions {
        common_options(&self.target, &self.user_agent, &self.group, wire)
    }

    /// Bounds one handshake step by the stall timeout and classifies its error.
    async fn step<T>(&self, what: &str, fut: impl Future<Output = Result<T, retina::Error>>) -> Result<T, SourceError> {
        self.step_status(what, fut).await.map_err(|(e, _)| e)
    }

    /// [`Self::step`], with the status of the answer the error came from.
    async fn step_status<T>(
        &self,
        what: &str,
        fut: impl Future<Output = Result<T, retina::Error>>,
    ) -> Result<T, (SourceError, Option<u16>)> {
        let timeout = self.target.stall_timeout;
        match tokio::time::timeout(timeout, fut).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(e)) => {
                debug!(source = %self.label, error = %e, "RTSP {what} failed");
                Err((classify_error(&e), e.status_code()))
            }
            Err(_) => {
                Err((SourceError::Unreachable(format!("no answer to {what} within {}s", timeout.as_secs())), None))
            }
        }
    }

    pub(crate) async fn connect(&self, wire: Wire, max_frame: usize) -> Result<Opened, SourceError> {
        if self.target.uses_tls()
            && !self.target.verify
            && self.target.pin.is_none()
            && !self.said_unverified.swap(true, Ordering::Relaxed)
        {
            // Once per source, not per reconnection: a camera with a
            // certificate of its own would fill the log.
            if self.target.scheme == "rtspx" {
                warn!(source = %self.label, "rtspx: the certificate is never checked");
            } else {
                warn!(source = %self.label, "rtsps: the certificate is not checked (add #verify to check it)");
            }
        }
        if let Some(left) = self.gate.closed_for() {
            // The speaker's session met the refusal, or this one did a moment
            // ago: the camera is left alone for the rest of the delay.
            debug!(source = %self.label, "credentials refused a moment ago; not asking for {} s", left.as_secs());
            return Err(SourceError::Auth);
        }
        let shortened = settle(&self.label, &self.group, &self.stale_wait).await;
        let result = self.handshake(wire, max_frame).await;
        match &result {
            Err(SourceError::Auth) => self.gate.refused(),
            Ok(_) => self.gate.accepted(),
            Err(_) => {}
        }
        if result.is_err() && shortened {
            // The camera may have refused for want of the old session's end.
            self.stale_wait.connection_failed();
        }
        result
    }

    /// DESCRIBE, SETUP and PLAY, once the previous session has been waited for.
    async fn handshake(&self, mut wire: Wire, max_frame: usize) -> Result<Opened, SourceError> {
        let mut session =
            self.step("DESCRIBE", Session::describe(self.target.url.clone(), self.session_options(wire))).await?;
        let mut fallback = None;
        let chosen = choose_streams(session.streams(), self.target.media);
        if chosen.is_empty() {
            return Err(SourceError::Protocol(match (self.target.media.video, self.target.media.audio) {
                (true, true) => "no video or audio stream in a codec oxrtc carries".into(),
                (true, false) => "no video stream in a codec oxrtc carries (#media=video)".into(),
                _ => "no audio stream in a codec oxrtc carries (#media=audio)".into(),
            }));
        }
        let mut set_up: Vec<Lane> = Vec::with_capacity(chosen.len());
        for (index, codec) in chosen {
            // Before the camera is asked for anything: a stream no depacketizer
            // takes is refused as retina's own did, at `demuxed()`.
            let depacketizer = depacketizer_of(session.streams().get(index), codec, max_frame)?;
            let options = SetupOptions::default().transport(self.setup_transport(wire));
            let mut attempt = self.step_status("SETUP", session.setup(index, options)).await;
            // `auto`: a camera that will not do UDP says so, and the same
            // stream is asked again over TCP on the connection it has, as
            // MediaMTX does (measured: one round trip).
            if self.fixed().is_none()
                && wire == Wire::Udp
                && set_up.is_empty()
                && let Err((_, Some(status))) = &attempt
                && UDP_REFUSALS.contains(status)
            {
                let status = *status;
                let memory = self.policy.fell_back();
                warn!(
                    source = %self.label,
                    "the camera refused UDP (status {status}); reading over TCP, UDP is tried again in {} s",
                    memory.as_secs()
                );
                wire = Wire::Tcp;
                fallback = Some(format!("udp: the camera answered {status} to SETUP"));
                let options = SetupOptions::default().transport(self.setup_transport(wire));
                attempt = self.step_status("SETUP", session.setup(index, options)).await;
            }
            match attempt.map_err(|(e, _)| e) {
                Ok(()) => set_up.push(Lane { stream: index, codec, depacketizer, jitter: Jitter::default() }),
                // A camera that refuses its microphone still has pictures. Only
                // a refusal the camera answered: after a timeout or a broken
                // connection the next answer may be the late SETUP's.
                Err(e)
                    if codec.kind() == MediaKind::Audio
                        && !set_up.is_empty()
                        && !matches!(e, SourceError::Unreachable(_)) =>
                {
                    debug!(source = %self.label, error = %e, "audio SETUP refused; continuing without audio");
                }
                Err(e) => return Err(e),
            }
        }
        // Many cameras omit or botch RTP-Info's rtptime with several streams.
        let play = PlayOptions::default().initial_timestamp(InitialTimestampPolicy::Permissive);
        let playing = self.step("PLAY", session.play(play)).await?;
        Ok(Opened { playing, lanes: set_up, wire, fallback })
    }

    async fn session(&self, sink: &ProducerSink) -> Result<(), SourceError> {
        let (opened, first) = self.open(sink.max_frame_bytes()).await?;
        let started = tokio::time::Instant::now();
        let udp_chosen = self.fixed().is_none() && opened.wire == Wire::Udp;
        let result = self.pump(opened, first, sink).await;
        if udp_chosen && started.elapsed() >= HEALTHY_AFTER && self.packets.load(Ordering::Relaxed) > 0 {
            // UDP carried this camera for a good while: what was learned
            // against it is forgotten.
            self.policy.held();
        }
        result
    }

    /// Reads a playing session into the core until it ends. `first` is the
    /// item `open` already took from it, if it waited for one.
    async fn pump(&self, opened: Opened, mut first: Option<First>, sink: &ProducerSink) -> Result<(), SourceError> {
        let Opened { mut playing, mut lanes, wire, fallback } = opened;
        let udp = wire == Wire::Udp;
        let _said = self.begin(playing.peer_addr(), wire, fallback);
        let mut tracks = tracks_of(playing.streams(), &lanes);
        sink.set_tracks(tracks.clone()).map_err(refused)?;
        debug!(source = %self.label, ?tracks, "RTSP session playing");
        // The stall clock runs from the last frame of the first set-up track
        // (the video one when there is video), not from the last item: RTCP
        // reports, or a microphone that keeps sending, must not hide a frozen
        // picture.
        let stall = self.target.stall_timeout;
        let mut deadline = tokio::time::Instant::now() + stall;
        // The access unit in progress is capped by the depacketizer
        // (`max_frame`, R11), so a camera that never ends one costs that much
        // memory, not the stall timeout's worth of it.
        let mut frames = Vec::new();
        let cut = Refusals::new();
        let now = tokio::time::Instant::now();
        let mut lost_said = (now.checked_sub(LOST_LOG_INTERVAL).unwrap_or(now), 0_u64);
        loop {
            let item = match first.take() {
                Some(item) => item,
                None => tokio::time::timeout_at(deadline, playing.next()).await.map_err(|_| SourceError::Stalled)?,
            };
            let packet = match item {
                None => return Err(SourceError::Ended),
                Some(Err(e)) => {
                    debug!(source = %self.label, error = %e, "RTSP session failed");
                    return Err(classify_error(&e));
                }
                Some(Ok(PacketItem::Rtp(packet))) => {
                    let seen = self.packets.fetch_add(1, Ordering::Relaxed) + 1;
                    let lost =
                        self.lost.fetch_add(u64::from(packet.loss()), Ordering::Relaxed) + u64::from(packet.loss());
                    if udp && seen.is_multiple_of(UDP_STATS_EVERY) {
                        self.note_udp(&playing);
                    }
                    if lost > lost_said.1 && lost_said.0.elapsed() >= LOST_LOG_INTERVAL {
                        // MediaMTX's "N RTP packets lost", said at most once
                        // an interval, and with the count of that interval.
                        warn!(source = %self.label, "{} RTP packets lost", lost - lost_said.1);
                        lost_said = (tokio::time::Instant::now(), lost);
                    }
                    packet
                }
                // Sender reports are retina's to read, for its own timestamps:
                // here each packet of the compound is only counted.
                Some(Ok(PacketItem::Rtcp(compound))) => {
                    self.rtcp.fetch_add(compound.pkts().fold(0, |count, _| count + 1), Ordering::Relaxed);
                    continue;
                }
                Some(Ok(_)) => continue,
            };
            let Some(index) = lanes.iter().position(|lane| lane.stream == packet.stream_id()) else { continue };
            if let Some(lane) = lanes.get_mut(index) {
                let timestamp = packet.timestamp();
                lane.jitter.packet(packet.ctx().received(), timestamp.timestamp(), timestamp.clock_rate());
            }
            self.jitter_us.store(mean_jitter_micros(&lanes), Ordering::Relaxed);
            let Some(lane) = lanes.get_mut(index) else { continue };
            frames.clear();
            // A packet that does not depacketize (or an access unit over the
            // cap) loses its picture, not the session: the depacketizer starts
            // over and the next access unit comes out whole.
            if let Err(error) = lane.depacketizer.push(packet.raw(), &mut frames) {
                // Counted in the source's `rejected`, as a frame the hub
                // refuses is; said at most once a second.
                sink.reject();
                if let Some(count) = cut.refused() {
                    debug!(source = %self.label, %error, count, "RTP packets refused");
                }
            }
            let Ok(track) = u8::try_from(index) else { continue };
            for depacketized in frames.drain(..) {
                if depacketized.new_parameters {
                    let fresh = tracks_of(playing.streams(), &lanes);
                    if fresh != tracks {
                        debug!(source = %self.label, ?fresh, "new codec parameters");
                        sink.set_tracks(fresh.clone()).map_err(refused)?;
                        tracks = fresh;
                    }
                }
                let frame = Frame::new(track, depacketized.pts, depacketized.keyframe, depacketized.data);
                if frame.track == PRIMARY_TRACK {
                    deadline = tokio::time::Instant::now() + stall;
                }
                match sink.publish(frame) {
                    Ok(()) => {}
                    // One bad frame is counted by the core and skipped; the camera stays up.
                    Err(e @ (PublishError::TooLarge { .. } | PublishError::Malformed(_))) => {
                        debug!(source = %self.label, error = %e, "frame refused");
                    }
                    Err(e) => return Err(refused(e)),
                }
            }
        }
    }
}

fn refused(e: PublishError) -> SourceError {
    SourceError::Refused(e.to_string())
}

/// The streams to set up, in SETUP order: the first video stream oxrtc
/// can carry, then the first such audio stream. Video goes first because
/// reference cameras mis-route interleaved channels when audio is set up first.
/// A kind the source's `#media=` leaves out is not set up at all: the camera
/// is never asked for it (D67).
pub(crate) fn choose_streams(streams: &[Stream], media: MediaFilter) -> Vec<(usize, Codec)> {
    let first = |kind: MediaKind| {
        streams.iter().enumerate().find_map(|(i, s)| stream_codec(s).filter(|c| c.kind() == kind).map(|c| (i, c)))
    };
    MediaKind::ALL.into_iter().filter(|kind| media.allows(*kind)).filter_map(first).collect()
}

/// The core's track list: the set-up streams in SETUP order, with the codec
/// parameters their depacketizers know so far (the SDP's, then the stream's).
fn tracks_of(streams: &[Stream], lanes: &[Lane]) -> Vec<TrackInfo> {
    lanes
        .iter()
        .filter_map(|lane| streams.get(lane.stream).map(|s| track_of(lane.codec, s, lane.depacketizer.params())))
        .collect()
}

impl SourceDriver for RtspDriver {
    fn stall_timeout(&self) -> Option<std::time::Duration> {
        Some(self.target.stall_timeout)
    }

    fn detail(&self) -> Option<SourceDetail> {
        let guard = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        let live = guard.as_ref()?;
        let transport = self.target.transport_name(live.wire.name());
        Some(SourceDetail {
            peer: Some(live.peer.to_string()),
            // go2rtc's word for it: the protocol, then how its media is carried.
            protocol: Some(format!("rtsp+{transport}")),
            transport: Some(transport.to_owned()),
            packets: self.packets.load(Ordering::Relaxed),
            lost: self.lost.load(Ordering::Relaxed),
            control_packets: self.rtcp.load(Ordering::Relaxed),
            jitter_us: self.jitter_us.load(Ordering::Relaxed),
            fallback: live.fallback.clone(),
            udp: (live.wire == Wire::Udp).then(|| UdpDetail {
                reordered: self.reordered.load(Ordering::Relaxed),
                duplicate: self.duplicate.load(Ordering::Relaxed),
                late: self.late.load(Ordering::Relaxed),
                dropped: self.dropped.load(Ordering::Relaxed),
            }),
        })
    }

    fn talker(&self) -> Option<Arc<dyn oxrtc_core::Talker>> {
        self.talker.clone().map(|talker| talker as Arc<dyn oxrtc_core::Talker>)
    }

    /// A refused attempt is one TCP connection, or one DESCRIBE answered.
    fn cheap_attempts(&self) -> bool {
        true
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        // Dropping the session (on cancel, on error, or when this future is
        // dropped) makes retina send TEARDOWN in the background.
        Box::pin(async move {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Ok(()),
                result = self.session(&sink) => result,
            }
        })
    }
}
