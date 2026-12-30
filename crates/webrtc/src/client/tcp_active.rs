//! ICE-TCP, the active side (RFC 6544): for a network that lets no UDP
//! through, the session connects to the peer's TCP passive candidates and
//! frames each packet by RFC 4571 ([`crate::rfc4571`]). ICE itself stays
//! str0m's: a connection that opens becomes a local candidate of the same
//! protocol, str0m pairs it with the peer's TCP candidates and checks,
//! nominates and keeps it alive as any other pair.
//!
//! Bounds: one connection per remote candidate, [`MAX_ATTEMPTS`] per session,
//! [`CONNECT_TIMEOUT`] each, frames of at most 64 KiB, [`SEND_QUEUE`] frames
//! waiting per connection (beyond, dropped, as a full UDP buffer would).
//! Only candidates the admission rule took ([`super::admit`]) are dialled.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tracing::debug;

use crate::rfc4571::{CHUNK, Deframer, framed};

/// Connections a session tries over its life.
pub(crate) const MAX_ATTEMPTS: usize = 8;
/// How long one connection may take to open.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Frames waiting to be written on one connection.
const SEND_QUEUE: usize = 256;
/// Events waiting for the session's task; a reader waits when it is full.
const EVENT_QUEUE: usize = 64;

/// The address of a candidate line that a TCP active side may connect to: a
/// `tcp` candidate of `tcptype passive` with an address and a port (RFC 6544
/// section 4.5). `active` and `so` ones are not dialled, nor is a candidate
/// that names no type.
pub(crate) fn passive_tcp(line: &str) -> Option<SocketAddr> {
    let line = line.trim();
    let line = line.strip_prefix("a=").unwrap_or(line);
    let mut fields = line.strip_prefix("candidate:")?.split_ascii_whitespace();
    let transport = fields.nth(2)?;
    let (address, port) = (fields.nth(1)?, fields.next()?);
    if !transport.eq_ignore_ascii_case("tcp") {
        return None;
    }
    let passive = std::iter::from_fn(|| fields.next())
        .skip_while(|field| *field != "tcptype")
        .nth(1)
        .is_some_and(|kind| kind.eq_ignore_ascii_case("passive"));
    let addr = SocketAddr::new(address.parse().ok()?, port.parse().ok()?);
    (passive && addr.port() != 0).then_some(addr)
}

/// Whether a candidate line is carried over UDP.
pub(crate) fn is_udp(line: &str) -> bool {
    line.split_ascii_whitespace().nth(2).is_some_and(|t| t.eq_ignore_ascii_case("udp"))
}

/// What a connection tells the session's task.
pub(crate) enum TcpEvent {
    /// A connection opened from `local` to `remote`.
    Open { local: SocketAddr },
    /// One frame the peer sent.
    Frame { local: SocketAddr, remote: SocketAddr, data: Vec<u8> },
    /// The connection is over, or never opened (`local` unknown then).
    Closed { local: Option<SocketAddr>, remote: SocketAddr },
}

enum Raw {
    Open { local: SocketAddr, remote: SocketAddr, writer: mpsc::Sender<Vec<u8>> },
    Other(TcpEvent),
}

/// The connections of one session. Dropped, every task and socket of it ends.
pub(crate) struct TcpLinks {
    /// Local addresses a connection is bound to; empty: the system chooses.
    bind: Vec<IpAddr>,
    /// Whether `bind` is a restriction: no address of the family, no attempt.
    restricted: bool,
    /// When the attempts start; `None` while nothing says they should.
    due: Option<Instant>,
    tried: Vec<SocketAddr>,
    writers: HashMap<(SocketAddr, SocketAddr), mpsc::Sender<Vec<u8>>>,
    events: mpsc::Receiver<Raw>,
    events_tx: mpsc::Sender<Raw>,
    tasks: JoinSet<()>,
}

impl TcpLinks {
    /// `bind` are the addresses connections may leave from, `restricted`
    /// whether the configuration narrowed them.
    pub(crate) fn new(bind: Vec<IpAddr>, restricted: bool) -> Self {
        let (events_tx, events) = mpsc::channel(EVENT_QUEUE);
        Self {
            bind,
            restricted,
            due: None,
            tried: Vec::new(),
            writers: HashMap::new(),
            events,
            events_tx,
            tasks: JoinSet::new(),
        }
    }

    /// Attempts may start at `at`; an earlier time already set stays.
    pub(crate) fn arm(&mut self, at: Instant) {
        self.due = Some(self.due.map_or(at, |due| due.min(at)));
    }

    /// No attempt is to be made: the session connected.
    pub(crate) fn disarm(&mut self) {
        self.due = None;
    }

    /// The time the attempts start, while it is ahead of `now`.
    pub(crate) fn wake(&self, now: Instant) -> Option<Instant> {
        self.due.filter(|due| *due > now)
    }

    /// Connects to each of `remotes` not tried yet, once the time has come.
    pub(crate) fn connect(&mut self, now: Instant, remotes: &[SocketAddr]) {
        if self.due.is_none_or(|due| now < due) {
            return;
        }
        for &remote in remotes {
            if self.tried.len() >= MAX_ATTEMPTS || self.tried.contains(&remote) {
                continue;
            }
            self.tried.push(remote);
            let Some(local) = self.source_for(remote.ip()) else {
                debug!(%remote, "no local address allowed for this TCP candidate");
                continue;
            };
            self.tasks.spawn(serve(local, remote, self.events_tx.clone()));
        }
    }

    /// `Some(None)`: the system chooses; `Some(Some(ip))`: bound to `ip`;
    /// `None`: the filters allow no address that reaches `remote`.
    fn source_for(&self, remote: IpAddr) -> Option<Option<IpAddr>> {
        if !self.restricted {
            return Some(None);
        }
        self.bind
            .iter()
            .copied()
            .find(|ip| ip.is_ipv4() == remote.is_ipv4() && ip.is_loopback() == remote.is_loopback())
            .map(Some)
    }

    /// Queues `data` for the connection of this pair; dropped when there is
    /// none or its queue is full.
    pub(crate) fn send(&self, local: SocketAddr, remote: SocketAddr, data: &[u8]) {
        if let Some(writer) = self.writers.get(&(local, remote))
            && let Some(frame) = framed(data)
        {
            let _ = writer.try_send(frame);
        }
    }

    /// The next thing a connection says. Cancel safe; pending while none does.
    pub(crate) async fn event(&mut self) -> TcpEvent {
        // The sender held here keeps the channel open.
        match self.events.recv().await {
            Some(Raw::Open { local, remote, writer }) => {
                self.writers.insert((local, remote), writer);
                TcpEvent::Open { local }
            }
            Some(Raw::Other(event)) => {
                if let TcpEvent::Closed { local: Some(local), remote } = &event {
                    self.writers.remove(&(*local, *remote));
                }
                event
            }
            None => std::future::pending().await,
        }
    }
}

async fn open(local: Option<IpAddr>, remote: SocketAddr) -> std::io::Result<TcpStream> {
    let socket = if remote.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    if let Some(ip) = local {
        socket.bind(SocketAddr::new(ip, 0))?;
    }
    socket.connect(remote).await
}

/// One connection, from its attempt to its end.
async fn serve(local: Option<IpAddr>, remote: SocketAddr, events: mpsc::Sender<Raw>) {
    let closed = |local| Raw::Other(TcpEvent::Closed { local, remote });
    let connected = tokio::time::timeout(CONNECT_TIMEOUT, open(local, remote)).await;
    let (stream, local) = match connected.map(|r| r.and_then(|s| s.local_addr().map(|a| (s, a)))) {
        Ok(Ok(pair)) => pair,
        Ok(Err(error)) => {
            debug!(%remote, %error, "ICE-TCP connection failed");
            let _ = events.send(closed(None)).await;
            return;
        }
        Err(_) => {
            debug!(%remote, "ICE-TCP connection timed out");
            let _ = events.send(closed(None)).await;
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    let (mut reader, mut writer) = stream.into_split();
    let (frames, mut queue) = mpsc::channel::<Vec<u8>>(SEND_QUEUE);
    if events.send(Raw::Open { local, remote, writer: frames }).await.is_err() {
        return;
    }
    let read = async {
        let mut chunk = [0u8; CHUNK];
        let mut deframer = Deframer::default();
        loop {
            let Some(bytes) = reader.read(&mut chunk).await.ok().filter(|n| *n > 0).and_then(|n| chunk.get(..n)) else {
                return;
            };
            deframer.push(bytes);
            while let Some(data) = deframer.frame() {
                let frame = Raw::Other(TcpEvent::Frame { local, remote, data: data.to_vec() });
                if events.send(frame).await.is_err() {
                    return;
                }
            }
        }
    };
    let write = async {
        while let Some(frame) = queue.recv().await {
            if writer.write_all(&frame).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = read => {}
        () = write => {}
    }
    let _ = events.send(closed(Some(local))).await;
}

#[cfg(test)]
#[path = "tcp_active_tests.rs"]
mod tests;
