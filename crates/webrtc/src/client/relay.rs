//! The ICE servers of one pulled session: a TURN allocation per `turn:` or
//! `turns:` URL (over UDP, TCP or TLS to the server, for a network that lets
//! no UDP through) and a STUN probe per `stun:` URL through the session's own
//! socket. The protocol and the drivers are the server side's
//! ([`crate::turn`]); here they live and end with the session: dropped, each
//! allocation is released at its server.
//!
//! Bounds: those of the URL reader and [`Wanted`] (four TURN and four STUN
//! servers), [`DATA_QUEUE`] relayed datagrams waiting (beyond, dropped).

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use oxrtc_core::{CancellationToken, IceServer as CoreServer};
use tokio::net::UdpSocket;
use tokio::sync::{Notify, mpsc};

use crate::stun::Hmac;
use crate::turn::driver::{Deliver, Relay};
use crate::turn::probe::Probe;
use crate::turn::servers::IceServer;
use crate::turn::wanted::Wanted;

/// Datagrams from the relays waiting for the session's task.
const DATA_QUEUE: usize = 1024;

/// A datagram a peer sent to one of the session's relayed addresses.
pub(crate) struct Relayed {
    pub(crate) peer: SocketAddr,
    pub(crate) relayed: SocketAddr,
    pub(crate) data: Vec<u8>,
}

pub(crate) struct Servers {
    relays: Vec<Arc<Relay>>,
    probes: Vec<Arc<Probe>>,
    /// Signalled when a server answers or fails.
    pub(crate) changed: Arc<Notify>,
    data: mpsc::Receiver<Relayed>,
    data_tx: mpsc::Sender<Relayed>,
    stop: CancellationToken,
}

impl Servers {
    /// The usable servers of `config`; `None` when there is none. `tls`
    /// overrides the system roots a `turns:` server is checked against.
    pub(crate) fn new(
        config: &[CoreServer],
        tls: Option<&Arc<oxrtc_net::Tls>>,
        cancel: &CancellationToken,
    ) -> Option<Self> {
        let entries: Vec<IceServer> = config
            .iter()
            .map(|server| IceServer {
                urls: server.urls.clone(),
                username: server.username.clone(),
                credential: server.credential.as_ref().map(|secret| secret.expose().to_owned()),
            })
            .collect();
        let wanted = Wanted::of(&entries, Vec::new(), crate::turn_rest::now_unix());
        if wanted.relays.is_empty() && wanted.probes.is_empty() {
            return None;
        }
        let stop = cancel.child_token();
        let (data_tx, data) = mpsc::channel(DATA_QUEUE);
        let relays = wanted
            .relays
            .into_iter()
            .map(|(url, credentials)| {
                let relay = Relay::new(url, credentials, stop.child_token());
                Arc::new(match tls {
                    Some(tls) => relay.trusting(tls.clone()),
                    None => relay,
                })
            })
            .collect();
        let probes = wanted.probes.into_iter().map(|url| Arc::new(Probe::new(url, stop.child_token()))).collect();
        Some(Self { relays, probes, changed: Arc::default(), data, data_tx, stop })
    }

    /// Whether a TURN server is among them.
    pub(crate) fn has_relay(&self) -> bool {
        !self.relays.is_empty()
    }

    /// Starts every server's task; the probes send from `socket`.
    pub(crate) fn start(&self, socket: &Arc<UdpSocket>, hmac: Hmac) {
        let data = self.data_tx.clone();
        let deliver: Deliver = Arc::new(move |bytes: &[u8], peer, relayed| {
            let _ = data.try_send(Relayed { peer, relayed, data: bytes.to_vec() });
        });
        for relay in &self.relays {
            tokio::spawn(relay.clone().run(hmac, deliver.clone(), self.changed.clone()));
        }
        for probe in &self.probes {
            tokio::spawn(probe.clone().run(socket.clone(), self.changed.clone()));
        }
    }

    /// Whether every server has given its first answer or failure.
    pub(crate) fn settled(&self) -> bool {
        self.relays.iter().all(|r| r.settled()) && self.probes.iter().all(|p| p.settled())
    }

    /// The relayed addresses allocated now.
    pub(crate) fn relayed(&self) -> Vec<SocketAddr> {
        self.relays.iter().filter_map(|r| r.relayed()).collect()
    }

    /// The session socket's addresses as the STUN servers see it, each once.
    pub(crate) fn reflexive(&self) -> Vec<SocketAddr> {
        let mut found: Vec<SocketAddr> = Vec::new();
        for mapped in self.probes.iter().filter_map(|p| p.mapped()) {
            if !found.contains(&mapped) {
                found.push(mapped);
            }
        }
        found
    }

    /// A datagram of the session's socket: consumed when it answers a probe.
    pub(crate) fn probe_answer(&self, source: SocketAddr, data: &[u8]) -> bool {
        self.probes.iter().any(|p| p.handle(source, data))
    }

    /// Permissions on every relay for the peer's candidate addresses.
    pub(crate) async fn permit(&self, ips: &[IpAddr]) {
        if ips.is_empty() {
            return;
        }
        for outgoing in self.relays.iter().filter_map(|r| r.permit(ips)) {
            outgoing.send().await;
        }
    }

    /// Sends `data` to `peer` from `local` when `local` is one of the
    /// session's relayed addresses; `false` when it is not.
    pub(crate) async fn send(&self, local: SocketAddr, peer: SocketAddr, data: &[u8]) -> bool {
        let Some(relay) = self.relays.iter().find(|r| r.relayed() == Some(local)) else { return false };
        if let Some(outgoing) = relay.send(peer, data) {
            outgoing.send().await;
        }
        true
    }

    /// The next datagram through a relay. Cancel safe; pending while none
    /// comes.
    pub(crate) async fn recv(&mut self) -> Relayed {
        // The sender held here keeps the channel open.
        match self.data.recv().await {
            Some(datagram) => datagram,
            None => std::future::pending().await,
        }
    }
}

impl Drop for Servers {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
