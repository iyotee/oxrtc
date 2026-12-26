//! The run of a listening MPEG-TS source (`udp://`, `udp+mpegts://`): bind the
//! socket, lock to the first sender of the stream, queue its datagrams and let
//! the pump read them as one byte stream through [`TsReader`].
//!
//! MediaMTX 1.21.3 does the same with one goroutine and a Go reader over its
//! socket; the differences are the sender lock ([`crate::sender`]), the bound
//! on what waits for the reader ([`crate::queue`]) and a ceiling of datagrams
//! a second.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use oxrtc_core::{BoxFuture, CancellationToken, ProducerSink, SourceDetail, SourceDriver, SourceError, UdpDetail};
use oxrtc_net::{ListenerRegistry, UdpListener, UdpSpec};
use oxrtc_rawfmt::{Format, Pump, PumpCounters, PumpSpec, ReaderOptions, Registry};
use tracing::{debug, info, warn};

use crate::queue::{MAX_QUEUED_BYTES, Producer, queue};
use crate::sender::{Admit, SenderLock};
use crate::ts_reader::{TsReader, TsStats};
use crate::udp_spec::UdpPlan;

/// Losses are said in the log at most this often (MediaMTX's counterdumper).
const LOST_LOG_INTERVAL: Duration = Duration::from_secs(10);

/// What `GET /api/streams` shows of a run, written by the socket's loop.
#[derive(Debug, Default)]
struct Shared {
    /// The sender once there is one, the address listened on until then;
    /// none when the source is not running.
    peer: Mutex<Option<String>>,
    datagrams: AtomicU64,
    other_sender: AtomicU64,
    not_the_format: AtomicU64,
    shed: AtomicU64,
    queue_full: AtomicU64,
    takeovers: AtomicU64,
}

impl Shared {
    fn reset(&self) {
        for counter in
            [&self.datagrams, &self.other_sender, &self.not_the_format, &self.shed, &self.queue_full, &self.takeovers]
        {
            counter.store(0, Ordering::Relaxed);
        }
    }

    fn set_peer(&self, peer: Option<String>) {
        *self.peer.lock().unwrap_or_else(PoisonError::into_inner) = peer;
    }
}

/// A listening MPEG-TS (or raw bitstream) source.
#[derive(Debug)]
pub struct UdpDriver {
    label: String,
    plan: UdpPlan,
    registry: ListenerRegistry,
    shared: Shared,
    stats: Arc<TsStats>,
}

impl UdpDriver {
    /// A source that listens as `plan` says, its socket taken from `registry`.
    pub fn new(label: String, plan: UdpPlan, registry: ListenerRegistry) -> Self {
        Self { label, plan, registry, shared: Shared::default(), stats: Arc::new(TsStats::default()) }
    }

    async fn bind(&self) -> Result<UdpListener, SourceError> {
        let mut spec = UdpSpec::new(self.plan.addr);
        spec.source = self.plan.source;
        spec.interface = self.plan.interface.clone();
        spec.rcvbuf_kib = self.plan.rcvbuf_kib;
        let listener =
            UdpListener::bind_in(&self.registry, spec).await.map_err(|e| SourceError::Unreachable(e.to_string()))?;
        if self.plan.addr.ip().is_unspecified() {
            info!(source = %self.label, "listening on {} (every interface, by the operator's choice)", listener.local_addr());
        }
        Ok(listener)
    }

    /// The readers this source's pump may build: MPEG-TS through the
    /// transport-stream source, and the bitstreams of the raw-format crate.
    fn readers(&self) -> Registry {
        let mut registry = Registry::builtin();
        let factory = TsReader::factory(self.label.clone(), self.plan.program, self.plan.probe_ms, self.stats.clone());
        registry.register(Format::MpegTs { stride: 188 }.family(), factory);
        registry
    }

    fn pump_spec(&self) -> PumpSpec {
        let mut options = ReaderOptions::default();
        options.fps = self.plan.fps;
        options.program = self.plan.program.map(u32::from);
        PumpSpec {
            format: Some(self.plan.format),
            // A listening source waits for its sender as long as it is let to:
            // the hub's own watchdog (`#timeout=`, `stall_timeout`) says when
            // it has waited enough.
            stall: Duration::MAX,
            options,
            ..PumpSpec::default()
        }
    }

    async fn session(&self, sink: &ProducerSink, cancel: &CancellationToken) -> Result<(), SourceError> {
        let listener = self.bind().await?;
        let address = listener.local_addr();
        debug!(source = %self.label, %address, format = %self.plan.format, "listening for a stream");
        self.shared.reset();
        self.stats.reset();
        self.shared.set_peer(Some(address.to_string()));
        let (producer, reader) = queue(MAX_QUEUED_BYTES);
        let pump = Pump::with_counters(Arc::new(self.readers()), Arc::new(PumpCounters::default()));
        let reading = pump.run(reader, self.pump_spec(), sink, cancel.clone());
        let taking = self.listen(listener, producer);
        tokio::select! {
            result = reading => result,
            result = taking => result,
        }
    }

    /// Takes datagrams from the socket for as long as the source runs: a
    /// failed socket is the only way out.
    async fn listen(&self, mut listener: UdpListener, producer: Producer) -> Result<(), SourceError> {
        let mut lock = SenderLock::new(self.plan.format, self.plan.max_pps);
        let mut holder: Option<SocketAddr> = None;
        let mut lost_said = (Instant::now(), 0_u64);
        loop {
            let datagram = listener.recv().await.map_err(|e| SourceError::Unreachable(e.to_string()))?;
            let now = Instant::now();
            let verdict = lock.admit(now, datagram.from, datagram.data);
            let turned = lock.turned();
            match verdict {
                Admit::Take => {
                    if lock.sender() != holder {
                        holder = lock.sender();
                        self.shared.set_peer(holder.map(|from| from.to_string()));
                        info!(source = %self.label, from = %datagram.from, "receiving from a new sender");
                    }
                    if producer.push(datagram.data) {
                        self.shared.datagrams.fetch_add(1, Ordering::Relaxed);
                    } else {
                        self.shared.queue_full.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Admit::Other => self.shared.other_sender.store(turned.other_sender, Ordering::Relaxed),
                Admit::NotTheFormat => self.shared.not_the_format.store(turned.not_the_format, Ordering::Relaxed),
                Admit::Shed => self.shared.shed.store(turned.shed, Ordering::Relaxed),
            }
            self.shared.takeovers.store(turned.takeovers, Ordering::Relaxed);
            if now.saturating_duration_since(lost_said.0) >= LOST_LOG_INTERVAL {
                let lost = self.stats.get().demux.discontinuities;
                if lost > lost_said.1 {
                    warn!(source = %self.label, "{} MPEG-TS packets lost", lost - lost_said.1);
                }
                lost_said = (now, lost);
            }
        }
    }
}

impl SourceDriver for UdpDriver {
    fn stall_timeout(&self) -> Option<Duration> {
        self.plan.timeout
    }

    fn detail(&self) -> Option<SourceDetail> {
        let peer = self.shared.peer.lock().unwrap_or_else(PoisonError::into_inner).clone()?;
        let load = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        let ts = self.stats.get().demux;
        let turned_away = load(&self.shared.other_sender)
            + load(&self.shared.not_the_format)
            + load(&self.shared.shed)
            + load(&self.shared.queue_full);
        Some(SourceDetail {
            peer: Some(peer),
            protocol: Some(if self.plan.is_ts() { "mpegts+udp" } else { "raw+udp" }.to_owned()),
            transport: Some("udp".to_owned()),
            packets: load(&self.shared.datagrams),
            // Each break of a continuity counter is at least one packet that
            // never arrived: the nearest thing a transport stream has to a
            // sequence number.
            lost: ts.discontinuities,
            control_packets: 0,
            jitter_us: 0,
            udp: Some(UdpDetail { reordered: 0, duplicate: ts.duplicates, late: 0, dropped: turned_away }),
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
                result = self.session(&sink, &cancel) => result,
            };
            self.shared.set_peer(None);
            result
        })
    }
}
