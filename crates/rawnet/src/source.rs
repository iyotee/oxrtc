//! The run of a listening RTP source: bind the sockets, read datagrams, put
//! them through the [`Receiver`] of their socket, depacketize what comes out
//! in order and publish the frames.

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use oxrtc_core::{
    BoxFuture, CancellationToken, Frame, MediaKind, ProducerSink, PublishError, Refusals, SourceDetail, SourceDriver,
    SourceError, TrackInfo, UdpDetail,
};
use oxrtc_depacketize::TrackDepacketizer;
use oxrtc_net::{ListenerRegistry, UdpListener, UdpSpec};
use tracing::{debug, info, warn};

use crate::receiver::{Counts, Receiver};
use crate::spec::{RtpPlan, TrackPlan};

/// Counters are copied out for `GET /api/streams` every this many datagrams.
const PUBLISH_EVERY: u64 = 32;
/// Losses are said in the log at most this often (MediaMTX's counterdumper).
const LOST_LOG_INTERVAL: Duration = Duration::from_secs(10);

/// What `GET /api/streams` shows of a run.
#[derive(Debug, Default)]
struct Shared {
    live: Mutex<Option<Live>>,
    packets: AtomicU64,
    lost: AtomicU64,
    control: AtomicU64,
    jitter_us: AtomicU64,
    reordered: AtomicU64,
    duplicate: AtomicU64,
    late: AtomicU64,
    dropped: AtomicU64,
}

#[derive(Debug, Clone)]
struct Live {
    /// The sender once there is one, the address listened on until then.
    peer: String,
}

impl Shared {
    fn publish(&self, counts: &[Counts], peer: Option<SocketAddr>, listening: &[SocketAddr], jitter_us: u64) {
        let sum = |field: fn(&Counts) -> u64| counts.iter().map(field).sum::<u64>();
        self.packets.store(sum(|c| c.packets), Ordering::Relaxed);
        self.lost.store(sum(|c| c.lost), Ordering::Relaxed);
        self.control.store(sum(|c| c.control), Ordering::Relaxed);
        self.reordered.store(sum(|c| c.reordered), Ordering::Relaxed);
        self.duplicate.store(sum(|c| c.duplicate), Ordering::Relaxed);
        self.late.store(sum(|c| c.late), Ordering::Relaxed);
        self.dropped.store(sum(|c| c.dropped), Ordering::Relaxed);
        self.jitter_us.store(jitter_us, Ordering::Relaxed);
        let peer = peer.or_else(|| listening.first().copied()).map(|a| a.to_string()).unwrap_or_default();
        *self.live.lock().unwrap_or_else(PoisonError::into_inner) = Some(Live { peer });
    }

    fn reset(&self) {
        for counter in [
            &self.packets,
            &self.lost,
            &self.control,
            &self.jitter_us,
            &self.reordered,
            &self.duplicate,
            &self.late,
            &self.dropped,
        ] {
            counter.store(0, Ordering::Relaxed);
        }
    }
}

/// A listening RTP source.
#[derive(Debug)]
pub struct RtpDriver {
    label: String,
    plan: RtpPlan,
    registry: ListenerRegistry,
    shared: Arc<Shared>,
}

/// The core track a plan track announces, with what its depacketizer knows.
fn track_info(plan: &TrackPlan, depacketizer: &TrackDepacketizer) -> TrackInfo {
    let spec = &plan.depacketizer;
    let params = depacketizer.params();
    match plan.codec.kind() {
        MediaKind::Video => TrackInfo {
            kind: MediaKind::Video,
            codec: plan.codec,
            clock_rate: spec.clock_rate.get(),
            channels: 1,
            params: oxrtc_core::CodecParams::None,
        }
        .with_params(params),
        MediaKind::Audio => {
            TrackInfo::audio(plan.codec, spec.clock_rate.get(), spec.channels.map_or(1, std::num::NonZeroU16::get))
                .with_params(params)
        }
        MediaKind::Data => {
            TrackInfo { clock_rate: spec.clock_rate.get(), ..TrackInfo::data(plan.codec) }.with_params(params)
        }
    }
}

fn refused(e: PublishError) -> SourceError {
    SourceError::Refused(e.to_string())
}

/// What turns in-order packets into published frames.
struct Lanes {
    depacketizers: Vec<TrackDepacketizer>,
    /// The tracks as last announced.
    tracks: Vec<TrackInfo>,
    frames: Vec<oxrtc_depacketize::Depacketized>,
    cut: Refusals,
}

/// What a packet needs besides the lanes.
#[derive(Clone, Copy)]
struct Ctx<'a> {
    sink: &'a ProducerSink,
    plan: &'a RtpPlan,
    label: &'a str,
}

/// The state of one run.
struct Run<'a> {
    plan: &'a RtpPlan,
    label: &'a str,
    sink: &'a ProducerSink,
    shared: &'a Shared,
    listening: Vec<SocketAddr>,
    receivers: Vec<Receiver>,
    lanes: Lanes,
    datagrams: u64,
    lost_said: (Instant, u64),
}

impl Run<'_> {
    /// Hands one datagram of socket `socket` to its receiver and publishes
    /// what comes out.
    fn datagram(&mut self, socket: usize, from: SocketAddr, data: &[u8]) -> Result<(), SourceError> {
        let now = Instant::now();
        let Self { receivers, lanes, plan, sink, label, .. } = self;
        let ctx = Ctx { sink, plan, label };
        let Some(receiver) = receivers.get_mut(socket) else { return Ok(()) };
        let mut failure: Option<SourceError> = None;
        let mut deliver = |track: usize, packet: &[u8]| {
            if failure.is_none() {
                failure = lanes.packet(ctx, track, packet).err();
            }
        };
        receiver.push(now, from, data, &mut deliver).map_err(|new| {
            info!(source = %label, track = new.track, "a new sender took the port after the first was silent; starting over");
            SourceError::Ended
        })?;
        self.after(now);
        match failure {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Gives up the packets that waited the whole reorder window.
    fn poll(&mut self) -> Result<(), SourceError> {
        let now = Instant::now();
        let Self { receivers, lanes, plan, sink, label, .. } = self;
        let ctx = Ctx { sink, plan, label };
        let mut failure: Option<SourceError> = None;
        let mut deliver = |track: usize, packet: &[u8]| {
            if failure.is_none() {
                failure = lanes.packet(ctx, track, packet).err();
            }
        };
        for receiver in receivers.iter_mut() {
            receiver.poll(now, &mut deliver);
        }
        self.after(now);
        match failure {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// The next time a held packet is given up.
    fn deadline(&self) -> Option<Instant> {
        self.receivers.iter().filter_map(Receiver::deadline).min()
    }

    /// Counters for the API, and the loss line of the log.
    fn after(&mut self, now: Instant) {
        self.datagrams += 1;
        if !self.datagrams.is_multiple_of(PUBLISH_EVERY) && self.datagrams != 1 {
            return;
        }
        let counts: Vec<Counts> = self.receivers.iter().map(Receiver::counts).collect();
        let jitter = self.receivers.iter().map(Receiver::jitter_us).max().unwrap_or(0);
        let peer = self.receivers.iter().find_map(Receiver::peer);
        self.shared.publish(&counts, peer, &self.listening, jitter);
        let lost: u64 = counts.iter().map(|c| c.lost).sum();
        if lost > self.lost_said.1 && now.saturating_duration_since(self.lost_said.0) >= LOST_LOG_INTERVAL {
            warn!(source = %self.label, "{} RTP packets lost", lost - self.lost_said.1);
            self.lost_said = (now, lost);
        }
    }
}

impl Lanes {
    /// One in-order packet of track `track` through its depacketizer to the sink.
    fn packet(&mut self, ctx: Ctx<'_>, track: usize, packet: &[u8]) -> Result<(), SourceError> {
        let Ctx { sink, plan, label } = ctx;
        let Self { depacketizers, tracks, frames, cut } = self;
        let Some(depacketizer) = depacketizers.get_mut(track) else { return Ok(()) };
        frames.clear();
        // A packet that does not depacketize loses its picture, not the run.
        if let Err(error) = depacketizer.push(packet, frames) {
            sink.reject();
            if let Some(count) = cut.refused() {
                debug!(source = %label, %error, count, "RTP packets refused");
            }
        }
        let Ok(index) = u8::try_from(track) else { return Ok(()) };
        for depacketized in frames.drain(..) {
            if depacketized.new_parameters {
                let fresh: Vec<TrackInfo> = plan
                    .tracks
                    .iter()
                    .zip(depacketizers.iter())
                    .map(|(plan, depacketizer)| track_info(plan, depacketizer))
                    .collect();
                if &fresh != tracks {
                    debug!(source = %label, ?fresh, "new codec parameters");
                    sink.set_tracks(fresh.clone()).map_err(refused)?;
                    *tracks = fresh;
                }
            }
            match sink.publish(Frame::new(index, depacketized.pts, depacketized.keyframe, depacketized.data)) {
                Ok(()) => {}
                Err(e @ (PublishError::TooLarge { .. } | PublishError::Malformed(_))) => {
                    debug!(source = %label, error = %e, "frame refused");
                }
                Err(e) => return Err(refused(e)),
            }
        }
        Ok(())
    }
}

impl RtpDriver {
    /// A source that listens as `plan` says, its sockets taken from `registry`.
    pub fn new(label: String, plan: RtpPlan, registry: ListenerRegistry) -> Self {
        Self { label, plan, registry, shared: Arc::new(Shared::default()) }
    }

    async fn bind(&self) -> Result<Vec<UdpListener>, SourceError> {
        let mut listeners = Vec::with_capacity(self.plan.addrs.len());
        for addr in &self.plan.addrs {
            let mut spec = UdpSpec::new(*addr);
            spec.source = self.plan.source;
            spec.interface = self.plan.interface.clone();
            spec.rcvbuf_kib = self.plan.rcvbuf_kib;
            let listener = UdpListener::bind_in(&self.registry, spec)
                .await
                .map_err(|e| SourceError::Unreachable(e.to_string()))?;
            if addr.ip().is_unspecified() {
                info!(source = %self.label, "listening on {} (every interface, by the operator's choice)", listener.local_addr());
            }
            listeners.push(listener);
        }
        Ok(listeners)
    }

    async fn session(&self, sink: &ProducerSink) -> Result<(), SourceError> {
        let mut listeners = self.bind().await?;
        let max_frame = sink.max_frame_bytes();
        let mut depacketizers = Vec::with_capacity(self.plan.tracks.len());
        for track in &self.plan.tracks {
            let depacketizer = TrackDepacketizer::new(track.depacketizer.clone(), track.codec, max_frame)
                .map_err(SourceError::Unsupported)?;
            depacketizers.push(depacketizer);
        }
        let receivers = (0..listeners.len())
            .map(|socket| {
                let tracks: Vec<(usize, u8, NonZeroU32)> = self
                    .plan
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.socket == socket)
                    .map(|(index, t)| (index, t.pt, t.depacketizer.clock_rate))
                    .collect();
                Receiver::new(&tracks, self.plan.max_pps)
            })
            .collect();
        let tracks: Vec<TrackInfo> =
            self.plan.tracks.iter().zip(&depacketizers).map(|(plan, d)| track_info(plan, d)).collect();
        sink.set_tracks(tracks.clone()).map_err(refused)?;
        let listening: Vec<SocketAddr> = listeners.iter().map(UdpListener::local_addr).collect();
        debug!(source = %self.label, ?listening, ?tracks, "listening for RTP");
        self.shared.reset();
        self.shared.publish(&[], None, &listening, 0);
        let now = Instant::now();
        let mut run = Run {
            plan: &self.plan,
            label: &self.label,
            sink,
            shared: &self.shared,
            listening,
            receivers,
            lanes: Lanes { depacketizers, tracks, frames: Vec::new(), cut: Refusals::new() },
            datagrams: 0,
            lost_said: (now, 0),
        };
        let (first, rest) = listeners.split_first_mut().ok_or_else(|| SourceError::Protocol("no socket".into()))?;
        let mut second = rest.first_mut();
        loop {
            let deadline = run.deadline().map(tokio::time::Instant::from_std);
            tokio::select! {
                datagram = first.recv() => {
                    let datagram = datagram.map_err(|e| SourceError::Unreachable(e.to_string()))?;
                    run.datagram(0, datagram.from, datagram.data)?;
                }
                datagram = async {
                    match second.as_mut() {
                        Some(listener) => listener.recv().await,
                        None => std::future::pending().await,
                    }
                } => {
                    let datagram = datagram.map_err(|e| SourceError::Unreachable(e.to_string()))?;
                    run.datagram(1, datagram.from, datagram.data)?;
                }
                () = async {
                    match deadline {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => run.poll()?,
            }
        }
    }
}

impl SourceDriver for RtpDriver {
    fn stall_timeout(&self) -> Option<Duration> {
        self.plan.timeout
    }

    fn detail(&self) -> Option<SourceDetail> {
        let live = self.shared.live.lock().unwrap_or_else(PoisonError::into_inner).clone()?;
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        Some(SourceDetail {
            peer: Some(live.peer),
            protocol: Some("rtp+udp".to_owned()),
            transport: Some("udp".to_owned()),
            packets: load(&self.shared.packets),
            lost: load(&self.shared.lost),
            control_packets: load(&self.shared.control),
            jitter_us: load(&self.shared.jitter_us),
            udp: Some(UdpDetail {
                reordered: load(&self.shared.reordered),
                duplicate: load(&self.shared.duplicate),
                late: load(&self.shared.late),
                dropped: load(&self.shared.dropped),
            }),
            fallback: None,
        })
    }

    /// A refused attempt is one bind.
    fn cheap_attempts(&self) -> bool {
        true
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            let result = tokio::select! {
                biased;
                () = cancel.cancelled() => Ok(()),
                result = self.session(&sink) => result,
            };
            *self.shared.live.lock().unwrap_or_else(PoisonError::into_inner) = None;
            result
        })
    }
}
