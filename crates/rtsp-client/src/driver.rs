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
    InitialTimestampPolicy, PacketItem, PlayOptions, Playing, ReceiverReportPolicy, ReorderOptions, Session,
    SessionGroup, SessionIdPolicy, SessionOptions, SetupOptions, Stream, TeardownPolicy, Transport,
    UdpTransportOptions,
};
use tracing::{debug, warn};

use crate::codec::{classify_error, depacketizer_of, stream_codec, track_of};
use crate::jitter::Jitter;
use crate::options::{ClientTransport, Transport as Carry};
use crate::stale::{MAX_STALE_WAIT, StaleWait};
use crate::target::CameraTarget;
use crate::tls::TlsConnector;

/// Largest RTSP response (head and body) read from a camera. A DESCRIBE
/// answer is a few KiB; anything this large is not a camera talking.
pub const MAX_RTSP_MESSAGE_BYTES: usize = 256 * 1024;

/// The track whose frames keep a session alive: the first one set up, which
/// is the video track whenever the camera has one.
const PRIMARY_TRACK: u8 = 0;

/// One set-up stream of the camera, and what turns its RTP packets into frames.
struct Lane {
    /// The stream's index in retina's session.
    stream: usize,
    codec: Codec,
    depacketizer: TrackDepacketizer,
    /// The interarrival jitter of this stream's packets.
    jitter: Jitter,
}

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
    target: CameraTarget,
    /// The source, redacted: what the logs name.
    label: String,
    user_agent: String,
    /// Tracks this source's torn-down sessions across reconnections.
    group: Arc<SessionGroup>,
    /// How an `rtsps` source reaches its camera; none for plain `rtsp`.
    connector: Option<Arc<TlsConnector>>,
    /// Whether the unchecked certificate has been said already.
    said_unverified: AtomicBool,
    /// What this camera has shown of its TEARDOWN: how long to wait for it.
    stale_wait: StaleWait,
    /// The camera's address while a session plays (`SourceDriver::detail`).
    peer: Mutex<Option<SocketAddr>>,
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

/// Clears what a session said of itself when it ends, however it ends.
struct Said<'a>(&'a RtspDriver);

impl Drop for Said<'_> {
    fn drop(&mut self) {
        *self.0.peer.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

impl RtspDriver {
    pub(crate) fn new(target: CameraTarget, label: String, user_agent: String, tls: Arc<Tls>) -> Self {
        let connector = target.tls.then(|| {
            Arc::new(TlsConnector::new(tls, target.verify, target.pin, target.stall_timeout, target.tls_port))
        });
        Self {
            target,
            label,
            user_agent,
            group: Arc::new(SessionGroup::default()),
            connector,
            said_unverified: AtomicBool::new(false),
            stale_wait: StaleWait::default(),
            peer: Mutex::new(None),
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

    /// Whether this source reads over UDP.
    fn is_udp(&self) -> bool {
        self.target.transport == Carry::Rtp(ClientTransport::Udp)
    }

    /// SETUP's transport for this source: TCP interleaved, or UDP unicast
    /// with the ports, buffer and reorder window the file says.
    fn setup_transport(&self) -> Transport {
        if !self.is_udp() {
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
    fn begin(&self, peer: Option<SocketAddr>) -> Said<'_> {
        self.packets.store(0, Ordering::Relaxed);
        self.lost.store(0, Ordering::Relaxed);
        self.rtcp.store(0, Ordering::Relaxed);
        self.jitter_us.store(0, Ordering::Relaxed);
        for counter in [&self.reordered, &self.duplicate, &self.late, &self.dropped] {
            counter.store(0, Ordering::Relaxed);
        }
        *self.peer.lock().unwrap_or_else(PoisonError::into_inner) = peer;
        Said(self)
    }

    fn session_options(&self) -> SessionOptions {
        let options = self.base_options();
        match &self.connector {
            Some(connector) => options.connector(connector.clone()),
            None => options,
        }
    }

    fn base_options(&self) -> SessionOptions {
        SessionOptions::default()
            .creds(self.target.creds.clone())
            .bind(self.target.bind)
            // Over UDP the camera paces and adapts by what it is told of the
            // loss and the jitter; over TCP nobody asks for reports.
            .receiver_reports(if self.is_udp() { ReceiverReportPolicy::Always } else { ReceiverReportPolicy::Default })
            .user_agent(self.user_agent.clone())
            .session_group(self.group.clone())
            .teardown(TeardownPolicy::Auto)
            // Some cameras answer each SETUP with a different session id.
            .session_id(SessionIdPolicy::UseFirst)
            .max_message_size(MAX_RTSP_MESSAGE_BYTES)
    }

    /// Bounds one handshake step by the stall timeout and classifies its error.
    async fn step<T>(&self, what: &str, fut: impl Future<Output = Result<T, retina::Error>>) -> Result<T, SourceError> {
        let timeout = self.target.stall_timeout;
        match tokio::time::timeout(timeout, fut).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(e)) => {
                debug!(source = %self.label, error = %e, "RTSP {what} failed");
                Err(classify_error(&e))
            }
            Err(_) => Err(SourceError::Unreachable(format!("no answer to {what} within {}s", timeout.as_secs()))),
        }
    }

    async fn connect(&self, max_frame: usize) -> Result<(Session<Playing>, Vec<Lane>), SourceError> {
        if self.connector.is_some()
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
        let stale = self.group.stale_sessions();
        let mut shortened = false;
        if stale.num_sessions > 0 {
            let budget = self.stale_wait.budget();
            shortened = budget < MAX_STALE_WAIT;
            // A silent camera is not waited for: its old session ends with
            // its connection, and the wait would only delay the first picture.
            if !budget.is_zero() {
                let settled = tokio::time::timeout(budget, self.group.await_stale_sessions(&stale)).await.is_ok();
                self.stale_wait.waited(settled);
                if !settled {
                    debug!(source = %self.label, "previous session not torn down yet; connecting anyway");
                }
            }
        }
        let result = self.handshake(max_frame).await;
        if result.is_err() && shortened {
            // The camera may have refused for want of the old session's end.
            self.stale_wait.connection_failed();
        }
        result
    }

    /// DESCRIBE, SETUP and PLAY, once the previous session has been waited for.
    async fn handshake(&self, max_frame: usize) -> Result<(Session<Playing>, Vec<Lane>), SourceError> {
        let mut session =
            self.step("DESCRIBE", Session::describe(self.target.url.clone(), self.session_options())).await?;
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
            let options = SetupOptions::default().transport(self.setup_transport());
            match self.step("SETUP", session.setup(index, options)).await {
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
        Ok((playing, set_up))
    }

    async fn session(&self, sink: &ProducerSink) -> Result<(), SourceError> {
        let (mut playing, mut lanes) = self.connect(sink.max_frame_bytes()).await?;
        let _said = self.begin(playing.peer_addr());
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
            let item = tokio::time::timeout_at(deadline, playing.next()).await.map_err(|_| SourceError::Stalled)?;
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
                    if self.is_udp() && seen.is_multiple_of(UDP_STATS_EVERY) {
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
        let peer = (*self.peer.lock().unwrap_or_else(PoisonError::into_inner))?;
        let transport = self.target.transport.name();
        Some(SourceDetail {
            peer: Some(peer.to_string()),
            // go2rtc's word for it: the protocol, then how its media is carried.
            protocol: Some(format!("rtsp+{transport}")),
            transport: Some(transport.to_owned()),
            packets: self.packets.load(Ordering::Relaxed),
            lost: self.lost.load(Ordering::Relaxed),
            control_packets: self.rtcp.load(Ordering::Relaxed),
            jitter_us: self.jitter_us.load(Ordering::Relaxed),
            udp: self.is_udp().then(|| UdpDetail {
                reordered: self.reordered.load(Ordering::Relaxed),
                duplicate: self.duplicate.load(Ordering::Relaxed),
                late: self.late.load(Ordering::Relaxed),
                dropped: self.dropped.load(Ordering::Relaxed),
            }),
        })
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
