//! The responder on the wire: joins the WS-Discovery group, feeds every
//! datagram to [`crate::responder::Responder`], and sends what it decides,
//! each answer after its random delay, each `Hello` and `Bye` repeated as
//! WS-Discovery 1.1 section 3.4 says (`MULTICAST_UDP_REPEAT` 2, a random
//! 50 to 250 ms then up to 450 ms between sends).
//!
//! It is started on purpose (the operator's `onvif.discovery.enabled`) and
//! refuses to start when there is nothing honest to say: no device whose
//! service is reachable beyond loopback, or no address on the interfaces it
//! was told to use.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use oxrtc_net::Interface;
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::counters::Counters;
use crate::device::DeviceEntry;
use crate::limiter::Limits;
use crate::matching::DeviceType;
use crate::responder::{Announcement, Reply, Responder};
use crate::socket::{
    DiscoveryListener, DiscoverySocketError, MulticastSender, sending_addresses_v4, sending_interfaces_v6,
};
use crate::subnets::{LocalAddr, read_local_addresses};
use crate::{DEFAULT_TTL, WSD_GROUP_V4, WSD_GROUP_V6, WSD_PORT};

/// How the responder is set up (`onvif.discovery.*`).
#[derive(Debug, Clone)]
pub struct ResponderConfig {
    /// Which interfaces it listens and announces on.
    pub interface: Interface,
    /// Whether `Hello` is sent at the start and when the devices change
    /// (`false`: answer `Probe`s only, nothing is ever announced).
    pub hello: bool,
    /// The TTL (hop limit) of what it sends.
    pub ttl: u32,
    /// Types added to every device's.
    pub extra_types: Vec<DeviceType>,
    /// Scopes added to every device's.
    pub extra_scopes: Vec<String>,
    /// The amplification bounds.
    pub limits: Limits,
    /// How often the host's addresses are read again.
    pub refresh: Duration,
}

impl Default for ResponderConfig {
    fn default() -> Self {
        Self {
            interface: Interface::default(),
            hello: true,
            ttl: DEFAULT_TTL,
            extra_types: Vec::new(),
            extra_scopes: Vec::new(),
            limits: Limits::default(),
            refresh: Duration::from_secs(30),
        }
    }
}

/// Why the responder did not start.
#[derive(Debug, Error)]
pub enum ResponderError {
    /// No device is reachable beyond loopback: it would advertise an
    /// address nobody can use.
    #[error(
        "WS-Discovery is on but no ONVIF device is listening beyond loopback: it would advertise an address nobody can use (make the device listen on a LAN address)"
    )]
    NothingReachable,
    /// The selected interfaces carry no usable address.
    #[error("WS-Discovery is on but the selected interface has no usable address")]
    NoAddress,
    /// The sockets could not be made.
    #[error(transparent)]
    Socket(#[from] DiscoverySocketError),
}

enum Command {
    Devices(Vec<DeviceEntry>, oneshot::Sender<()>),
    Discoverable(bool, oneshot::Sender<()>),
    Stop(oneshot::Sender<()>),
}

/// A running responder.
pub struct ResponderService {
    commands: mpsc::Sender<Command>,
    task: JoinHandle<()>,
    counters: Arc<Counters>,
    joined: Vec<String>,
}

type Sender4 = (Ipv4Addr, Arc<MulticastSender>);
type Sender6 = (u32, Arc<MulticastSender>);

struct Senders {
    v4: Vec<Sender4>,
    v6: Vec<Sender6>,
}

/// The selected addresses of this host, from the system's table.
fn selected_locals(interface: &Interface) -> Vec<LocalAddr> {
    let v4 = sending_addresses_v4(interface).unwrap_or_default();
    let v6 = sending_interfaces_v6(interface).unwrap_or_default();
    read_local_addresses()
        .into_iter()
        .filter(|l| match l.ip {
            IpAddr::V4(ip) => v4.contains(&ip),
            IpAddr::V6(_) => l.index.is_some_and(|i| v6.contains(&i)),
        })
        .collect()
}

fn build_senders(locals: &[LocalAddr], ttl: u32, previous: Option<&Senders>) -> Senders {
    let mut out = Senders { v4: Vec::new(), v6: Vec::new() };
    for l in locals {
        match l.ip {
            IpAddr::V4(ip) if !out.v4.iter().any(|(a, _)| *a == ip) => {
                let kept = previous.and_then(|p| p.v4.iter().find(|(a, _)| *a == ip));
                match kept {
                    Some(k) => out.v4.push(k.clone()),
                    None => match MulticastSender::bind_v4(ip, ttl) {
                        Ok(s) => out.v4.push((ip, Arc::new(s))),
                        Err(error) => tracing::warn!(%ip, %error, "wsd responder: no sender on this address"),
                    },
                }
            }
            IpAddr::V6(_) => {
                let Some(index) = l.index else { continue };
                if out.v6.iter().any(|(i, _)| *i == index) {
                    continue;
                }
                match previous.and_then(|p| p.v6.iter().find(|(i, _)| *i == index)) {
                    Some(k) => out.v6.push(k.clone()),
                    None => {
                        if let Ok(s) = MulticastSender::bind_v6(index, ttl) {
                            out.v6.push((index, Arc::new(s)));
                        }
                    }
                }
            }
            IpAddr::V4(_) => {}
        }
    }
    out
}

impl Senders {
    /// The sender a unicast answer to `to` leaves from: the one on the
    /// prober's own subnet, the first one for a prober on this host.
    fn for_peer(&self, locals: &[LocalAddr], to: SocketAddr) -> Option<Arc<MulticastSender>> {
        match to {
            SocketAddr::V4(peer) => {
                let local = locals.iter().find(|l| l.ip.is_ipv4() && l.contains(IpAddr::V4(*peer.ip())));
                let ip = match local.map(|l| l.ip) {
                    Some(IpAddr::V4(ip)) => ip,
                    _ => self.v4.first()?.0,
                };
                self.v4.iter().find(|(a, _)| *a == ip).map(|(_, s)| Arc::clone(s))
            }
            SocketAddr::V6(peer) => {
                let scope = peer.scope_id();
                let by_scope = self.v6.iter().find(|(i, _)| *i == scope);
                by_scope.or_else(|| self.v6.first()).map(|(_, s)| Arc::clone(s))
            }
        }
    }

    /// The sender and group address an announcement leaves by.
    fn for_announcement(&self, via: &LocalAddr) -> Option<(Arc<MulticastSender>, SocketAddr)> {
        match via.ip {
            IpAddr::V4(ip) => {
                let sender = self.v4.iter().find(|(a, _)| *a == ip)?;
                Some((Arc::clone(&sender.1), SocketAddr::V4(SocketAddrV4::new(WSD_GROUP_V4, WSD_PORT))))
            }
            IpAddr::V6(_) => {
                let index = via.index?;
                let sender = self.v6.iter().find(|(i, _)| *i == index)?;
                Some((Arc::clone(&sender.1), SocketAddr::V6(SocketAddrV6::new(WSD_GROUP_V6, WSD_PORT, 0, index))))
            }
        }
    }
}

fn unix_seconds() -> u32 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
}

/// Sends one multicast message `MULTICAST_UDP_REPEAT` more times than the
/// first, with the delays WS-Discovery 1.1 gives: `UDP_MIN_DELAY` 50 ms to
/// `UDP_MAX_DELAY` 250 ms, the range doubling up to `UDP_UPPER_DELAY` 450 ms.
async fn send_repeated(sender: Arc<MulticastSender>, group: SocketAddr, data: Vec<u8>, initial_delay: Duration) {
    tokio::time::sleep(initial_delay).await;
    let mut ceiling = 250u64;
    for round in 0..3 {
        if let Err(error) = sender.send_to(&data, group).await {
            tracing::debug!(%group, %error, "wsd responder: a multicast send failed");
        }
        if round < 2 {
            tokio::time::sleep(Duration::from_millis(fastrand::u64(50..=ceiling))).await;
            ceiling = (ceiling * 2).min(450);
        }
    }
}

async fn send_reply(sender: Arc<MulticastSender>, reply: Reply) {
    tokio::time::sleep(reply.delay).await;
    if let Err(error) = sender.send_to(&reply.data, reply.to).await {
        tracing::debug!(to = %reply.to, %error, "wsd responder: an answer could not be sent");
    }
}

struct Runner {
    responder: Responder,
    locals: Vec<LocalAddr>,
    senders: Senders,
    config: ResponderConfig,
    counters: Arc<Counters>,
    announcing: Vec<JoinHandle<()>>,
}

impl Runner {
    /// Sends announcements; `wait` makes the call return once they are out
    /// (a `Bye` at stop), otherwise they go out in the background after the
    /// `APP_MAX_DELAY` jitter (a `Hello`).
    async fn announce(&mut self, announcements: Vec<Announcement>, wait: bool) {
        if !self.config.hello {
            return;
        }
        let mut sends = Vec::new();
        for a in announcements {
            let Some((sender, group)) = self.senders.for_announcement(&a.via) else { continue };
            let delay = if wait { Duration::ZERO } else { Duration::from_millis(fastrand::u64(0..=500)) };
            sends.push(tokio::spawn(send_repeated(sender, group, a.data, delay)));
        }
        if wait {
            for s in sends {
                let _ = s.await;
            }
        } else {
            self.announcing.retain(|h| !h.is_finished());
            self.announcing.extend(sends);
        }
    }

    async fn refresh(&mut self) {
        let locals = selected_locals(&self.config.interface);
        if locals == self.locals {
            return;
        }
        self.senders = build_senders(&locals, self.config.ttl, Some(&self.senders));
        self.locals = locals.clone();
        let announcements = self.responder.set_locals(locals);
        self.announce(announcements, false).await;
    }

    fn answer(&self, reply: Reply) {
        if let Some(sender) = self.senders.for_peer(&self.locals, reply.to) {
            tokio::spawn(send_reply(sender, reply));
        }
    }

    fn log_drops(&self, last: &mut u64) {
        let dropped = self.counters.dropped();
        if dropped > *last {
            tracing::info!(
                dropped = dropped - *last,
                "wsd responder: probes dropped in the last minute (spoofed source, rate limit, repeat, unreachable or too large)"
            );
        }
        *last = dropped;
    }
}

async fn run(
    mut runner: Runner,
    mut listener: DiscoveryListener,
    mut commands: mpsc::Receiver<Command>,
    devices: Vec<DeviceEntry>,
) {
    let announcements = runner.responder.set_devices(devices);
    runner.announce(announcements, false).await;
    let mut refresh = tokio::time::interval(runner.config.refresh.max(Duration::from_millis(100)));
    refresh.tick().await;
    let mut report = tokio::time::interval(Duration::from_secs(60));
    report.tick().await;
    let mut reported = 0u64;
    loop {
        tokio::select! {
            received = listener.recv() => {
                let received = match received {
                    Ok(r) => r,
                    Err(error) => {
                        tracing::warn!(%error, "wsd responder: the discovery socket failed, the responder stops");
                        break;
                    }
                };
                if let Some(reply) = runner.responder.handle(&received.data, received.from, Instant::now()) {
                    runner.answer(reply);
                }
            }
            command = commands.recv() => match command {
                Some(Command::Devices(devices, done)) => {
                    let announcements = runner.responder.set_devices(devices);
                    runner.announce(announcements, false).await;
                    let _ = done.send(());
                }
                Some(Command::Discoverable(on, done)) => {
                    let announcements = runner.responder.set_discoverable(on);
                    runner.announce(announcements, !on).await;
                    let _ = done.send(());
                }
                Some(Command::Stop(done)) => {
                    for h in runner.announcing.drain(..) {
                        h.abort();
                    }
                    if runner.responder.discoverable() && runner.config.hello {
                        let byes = runner.responder.goodbyes();
                        runner.announce(byes, true).await;
                    }
                    let _ = done.send(());
                    break;
                }
                None => break,
            },
            _ = refresh.tick() => runner.refresh().await,
            _ = report.tick() => runner.log_drops(&mut reported),
        }
    }
    for h in runner.announcing.drain(..) {
        h.abort();
    }
}

impl ResponderService {
    /// Starts the responder for `devices`.
    pub async fn start(config: ResponderConfig, devices: Vec<DeviceEntry>) -> Result<Self, ResponderError> {
        if !devices.iter().any(DeviceEntry::is_reachable_beyond_loopback) {
            return Err(ResponderError::NothingReachable);
        }
        let locals = selected_locals(&config.interface);
        if locals.is_empty() {
            return Err(ResponderError::NoAddress);
        }
        let listener = DiscoveryListener::bind(config.interface.clone()).await?;
        let senders = build_senders(&locals, config.ttl, None);
        if senders.v4.is_empty() && senders.v6.is_empty() {
            return Err(ResponderError::NoAddress);
        }
        let mut responder =
            Responder::new(unix_seconds(), config.extra_types.clone(), config.extra_scopes.clone(), config.limits);
        responder.set_locals(locals.clone());
        let counters = responder.counters();
        let joined = listener.joined().to_vec();
        let runner =
            Runner { responder, locals, senders, config, counters: Arc::clone(&counters), announcing: Vec::new() };
        let (commands, receiver) = mpsc::channel(8);
        let task = tokio::spawn(run(runner, listener, receiver, devices));
        Ok(Self { commands, task, counters, joined })
    }

    /// The counters of what was answered and dropped.
    pub fn counters(&self) -> Arc<Counters> {
        Arc::clone(&self.counters)
    }

    /// The interfaces the group was joined on.
    pub fn joined(&self) -> &[String] {
        &self.joined
    }

    /// The devices are now `devices` (a virtual device came or went, a
    /// scope changed).
    pub async fn set_devices(&self, devices: Vec<DeviceEntry>) {
        let (done, wait) = oneshot::channel();
        if self.commands.send(Command::Devices(devices, done)).await.is_ok() {
            let _ = wait.await;
        }
    }

    /// `SetDiscoveryMode`.
    pub async fn set_discoverable(&self, discoverable: bool) {
        let (done, wait) = oneshot::channel();
        if self.commands.send(Command::Discoverable(discoverable, done)).await.is_ok() {
            let _ = wait.await;
        }
    }

    /// Says `Bye` for every device (when announcing is on) and stops.
    pub async fn stop(self) {
        let (done, wait) = oneshot::channel();
        if self.commands.send(Command::Stop(done)).await.is_ok() {
            let _ = wait.await;
        }
        let _ = self.task.await;
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
