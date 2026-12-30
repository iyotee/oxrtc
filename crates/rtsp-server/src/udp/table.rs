//! Who the shared sockets' datagrams belong to.
//!
//! A reading session is known by where its client listens: the address of
//! its TCP connection and the ports of its `client_port` pair. A datagram that
//! comes from any other address and port is a stranger's and is dropped. A
//! report that does come from one is believed only when it is about the
//! stream this server sends that client (the SSRC the server chose, 32 random
//! bits): a host that merely spoofs the client's address and port, and cannot
//! read the stream, cannot keep its session alive or end it.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use oxrtc_core::CancellationToken;

use super::inbound::TrackIn;
use super::rtcp::{Block, Packet};

/// Most tracks registered at once, every session together. A session is a
/// connection and the connections are bounded, so this is a backstop.
pub(crate) const MAX_REGISTERED: usize = 16 * 1024;

/// What a session's client reported last (RFC 3550 6.4.1), for the log and
/// the session listing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReceiverStats {
    /// Receiver reports taken.
    pub reports: u64,
    /// Fraction lost since the report before, in 256ths.
    pub fraction_lost: u8,
    /// Packets lost since the start.
    pub cumulative_lost: i32,
    /// Interarrival jitter, in the clock units of the stream.
    pub jitter: u32,
}

/// What the mux and the reading session share about one session.
#[derive(Debug)]
pub(crate) struct Session {
    epoch: Instant,
    /// Milliseconds after `epoch` of the last report taken; 0 for none yet.
    last_report_ms: AtomicU64,
    reports: AtomicU64,
    fraction_lost: AtomicU32,
    cumulative_lost: AtomicI32,
    jitter: AtomicU32,
    /// The SSRC the client reports with, locked by its first valid report.
    reporter: Mutex<Option<u32>>,
    /// Cancelled when the client says goodbye over RTCP.
    pub(crate) bye: CancellationToken,
}

impl Session {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            epoch: Instant::now(),
            last_report_ms: AtomicU64::new(0),
            reports: AtomicU64::new(0),
            fraction_lost: AtomicU32::new(0),
            cumulative_lost: AtomicI32::new(0),
            jitter: AtomicU32::new(0),
            reporter: Mutex::new(None),
            bye: CancellationToken::new(),
        })
    }

    /// When the last report was taken, if any was.
    pub(crate) fn last_report(&self) -> Option<Instant> {
        match self.last_report_ms.load(Ordering::Acquire) {
            0 => None,
            ms => self.epoch.checked_add(Duration::from_millis(ms)),
        }
    }

    pub(crate) fn stats(&self) -> ReceiverStats {
        ReceiverStats {
            reports: self.reports.load(Ordering::Relaxed),
            fraction_lost: self.fraction_lost.load(Ordering::Relaxed) as u8,
            cumulative_lost: self.cumulative_lost.load(Ordering::Relaxed),
            jitter: self.jitter.load(Ordering::Relaxed),
        }
    }

    fn reporter(&self) -> MutexGuard<'_, Option<u32>> {
        self.reporter.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take_report(&self, reporter: u32, block: &Block) -> bool {
        {
            let mut locked = self.reporter();
            match *locked {
                None => *locked = Some(reporter),
                Some(known) if known == reporter => {}
                // Another reporter behind the same address and port: not
                // the one this session began with.
                Some(_) => return false,
            }
        }
        let ms = u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX).max(1);
        self.last_report_ms.store(ms, Ordering::Release);
        self.reports.fetch_add(1, Ordering::Relaxed);
        self.fraction_lost.store(u32::from(block.fraction_lost), Ordering::Relaxed);
        self.cumulative_lost.store(block.cumulative_lost, Ordering::Relaxed);
        self.jitter.store(block.jitter, Ordering::Relaxed);
        true
    }

    fn take_goodbye(&self, sources: &[u32]) -> bool {
        let reporter = *self.reporter();
        match reporter {
            Some(known) if sources.contains(&known) => {
                self.bye.cancel();
                true
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
struct Slot {
    owner: Owner,
}

/// Whose a registered port is.
#[derive(Debug, Clone)]
enum Owner {
    /// A reader's: this server sends the stream with `ssrc`, the client sends
    /// reports about it.
    Reader { session: Arc<Session>, ssrc: u32 },
    /// A publisher's track: its datagrams are the stream.
    Publisher(Arc<TrackIn>),
    /// A publisher's track this server does not carry: heard and let go.
    Ignored,
}

/// What a datagram on the RTP socket from a registered client is to be.
#[derive(Debug, Clone)]
pub(crate) enum RtpTarget {
    /// A reader's hole punch.
    Punch,
    /// A publisher's media.
    Media(Arc<TrackIn>),
    /// A publisher's media of a track nobody carries.
    Ignored,
}

#[derive(Debug, Default)]
struct Inner {
    rtp: HashMap<(IpAddr, u16), Slot>,
    rtcp: HashMap<(IpAddr, u16), Slot>,
}

/// What a datagram turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Taken {
    /// From no registered client.
    Stranger,
    /// From one, and about its stream: it kept the session alive.
    Report,
    /// From one, a goodbye of its own.
    Goodbye,
    /// From one, and not about its stream, or from another reporter.
    Foreign,
}

/// The registered tracks, by the address and port their client sends from.
#[derive(Debug, Default)]
pub(crate) struct Table {
    inner: Mutex<Inner>,
}

/// Why a track could not be registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    /// Another session of this address listens on one of these ports.
    InUse,
    /// The table is full.
    Full,
}

/// A registered track; leaves the table when dropped.
#[derive(Debug)]
pub(crate) struct Registration {
    table: Arc<Table>,
    key_rtp: (IpAddr, u16),
    key_rtcp: (IpAddr, u16),
}

impl Table {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a track of `session` sent with `ssrc` to `ip`, whose client
    /// listens on `ports` (RTP, RTCP).
    pub(crate) fn register(
        self: &Arc<Self>,
        ip: IpAddr,
        ports: (u16, u16),
        ssrc: u32,
        session: &Arc<Session>,
    ) -> Result<Registration, Refused> {
        self.insert(ip, ports, Owner::Reader { session: session.clone(), ssrc })
    }

    /// Registers a track of a publisher at `ip`, whose client sends from
    /// `ports` (RTP, RTCP): `track` takes what comes from them, `None` for a
    /// track whose data is dropped.
    pub(crate) fn register_publisher(
        self: &Arc<Self>,
        ip: IpAddr,
        ports: (u16, u16),
        track: Option<Arc<TrackIn>>,
    ) -> Result<Registration, Refused> {
        self.insert(ip, ports, track.map_or(Owner::Ignored, Owner::Publisher))
    }

    fn insert(self: &Arc<Self>, ip: IpAddr, ports: (u16, u16), owner: Owner) -> Result<Registration, Refused> {
        let (key_rtp, key_rtcp) = ((ip, ports.0), (ip, ports.1));
        let mut inner = self.lock();
        if inner.rtp.len() >= MAX_REGISTERED {
            return Err(Refused::Full);
        }
        // The RTP port of one is never the RTCP port of another: a client
        // could not tell whose datagram it got.
        if inner.rtp.contains_key(&key_rtp)
            || inner.rtcp.contains_key(&key_rtcp)
            || inner.rtp.contains_key(&key_rtcp)
            || inner.rtcp.contains_key(&key_rtp)
        {
            return Err(Refused::InUse);
        }
        let slot = Slot { owner };
        inner.rtp.insert(key_rtp, slot.clone());
        inner.rtcp.insert(key_rtcp, slot);
        Ok(Registration { table: self.clone(), key_rtp, key_rtcp })
    }

    /// Tracks registered.
    pub(crate) fn len(&self) -> usize {
        self.lock().rtp.len()
    }

    /// What `ip` and `port` are to the RTP socket: a registered client's
    /// port, or nothing.
    pub(crate) fn rtp_target(&self, ip: IpAddr, port: u16) -> Option<RtpTarget> {
        let inner = self.lock();
        Some(match &inner.rtp.get(&(ip, port))?.owner {
            Owner::Reader { .. } => RtpTarget::Punch,
            Owner::Publisher(track) => RtpTarget::Media(track.clone()),
            Owner::Ignored => RtpTarget::Ignored,
        })
    }

    /// Whether `ip` and `port` are a registered client's RTCP port.
    pub(crate) fn knows_rtcp(&self, ip: IpAddr, port: u16) -> bool {
        self.lock().rtcp.contains_key(&(ip, port))
    }

    /// A datagram of the RTCP socket from `ip` and `port`.
    pub(crate) fn take_rtcp(&self, ip: IpAddr, port: u16, packets: &[Packet]) -> Taken {
        let Some(slot) = self.lock().rtcp.get(&(ip, port)).cloned() else { return Taken::Stranger };
        let (session, ssrc) = match slot.owner {
            Owner::Reader { session, ssrc } => (session, ssrc),
            Owner::Publisher(track) => return track.rtcp(packets, std::time::Instant::now()),
            // A track nobody carries has nothing to report on.
            Owner::Ignored => return Taken::Foreign,
        };
        let mut taken = Taken::Foreign;
        for packet in packets {
            match packet {
                Packet::Report { reporter, blocks } => {
                    if let Some(block) = blocks.iter().find(|b| b.source == ssrc)
                        && session.take_report(*reporter, block)
                    {
                        taken = Taken::Report;
                    }
                }
                Packet::Bye { sources } => {
                    if session.take_goodbye(sources) {
                        taken = Taken::Goodbye;
                    }
                }
                Packet::Sender { .. } => {}
            }
        }
        taken
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut inner = self.table.lock();
        inner.rtp.remove(&self.key_rtp);
        inner.rtcp.remove(&self.key_rtcp);
    }
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
