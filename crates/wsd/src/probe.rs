//! The WS-Discovery `Probe` client: sends a `Probe` on every selected
//! interface, 3 times with a jittered gap (the OASIS WS-Discovery 1.1 UDP
//! repeat schedule), and collects the `ProbeMatches` that answer it, every
//! one checked against the `Probe`'s own `MessageID` before being kept
//! (anything whose `RelatesTo` does not match is a stale or spoofed answer:
//! ignored, never merged in). go2rtc's own client (section 1.2) sends one
//! Probe, never repeats it, keeps only the first interface and a fixed
//! 5-second window with no early exit and no `RelatesTo` check at all.

use std::net::{IpAddr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::time::Duration;

use oxrtc_net::Interface;
use thiserror::Error;
use tokio::sync::mpsc;

use oxrtc_onvif::match_rules::MatchRule;
use oxrtc_onvif::wsd::{Datagram, Dialect, MAX_DATAGRAM, Message, Probe as ProbeBody, Target};
use oxrtc_onvif::wsd_device::DiscoveredDevice;
use oxrtc_onvif::xml::QName;

use crate::collector::{Collector, Found, MAX_DEVICES};

use crate::socket::{DiscoveryListener, DiscoverySocketError, MulticastSender, sending_addresses_v4};
use crate::{DEFAULT_TTL, WSD_GROUP_V4, WSD_PORT};

/// Why a probe could not run at all (not finding zero devices, which is a
/// normal, successful answer).
#[derive(Debug, Error)]
pub enum ProbeError {
    /// No interface could be used to send from.
    #[error("no interface to probe from: {0}")]
    NoInterface(DiscoverySocketError),
}

/// What [`Probe::run`] is asked to do.
#[derive(Debug, Clone)]
pub struct ProbeSpec {
    /// The `d:Types` the `Probe` itself carries. WS-Discovery makes them a
    /// conjunction (a device answers only if it advertises EVERY one), so the
    /// default is none, which asks everything, as go2rtc's and Home
    /// Assistant's own probes do (measured on the real client: a `Probe` for
    /// `dn:NetworkVideoTransmitter tds:Device` was answered with an empty
    /// `ProbeMatches` by a device that advertises the first type only).
    /// Which answers are kept is [`ProbeSpec::onvif_only`], not this.
    pub types: Vec<QName>,
    /// Keep only what is an ONVIF device: it advertises the
    /// `NetworkVideoTransmitter` type or an `onvif://www.onvif.org/...`
    /// scope. go2rtc's own client accepts any datagram whose text contains
    /// the word `onvif`, and the probe's group is shared with printers and
    /// NVRs that answer an empty `Probe` too. The type is compared by its
    /// local name: its prefix is the answering device's choice (Home
    /// Assistant's `WSDiscovery` invents a random one).
    pub onvif_only: bool,
    /// The `d:Scopes` filter.
    pub scopes: Vec<String>,
    /// How the answering device compares [`ProbeSpec::scopes`] with its own.
    pub match_by: MatchRule,
    /// Which interface(s) to send from and, when [`ProbeSpec::listen_for_hello`]
    /// is set, to listen for a `Hello` on.
    pub interface: Interface,
    /// How long the whole probe may run.
    pub window: Duration,
    /// Once at least one device has answered, stop early after this much
    /// quiet rather than waiting out the full window.
    pub quiet_after: Duration,
    /// At most this many devices are returned ([`MAX_DEVICES`] is the hard
    /// ceiling regardless).
    pub max_devices: usize,
    /// The multicast TTL/hop limit the `Probe` itself leaves with (Home
    /// Assistant's `WSDiscovery` client uses 4, `config_flow.py` line 61).
    pub ttl: u32,
    /// Also join the discovery group and read `Hello` announcements for the
    /// window's duration (a bonus beyond a `Probe`/`ProbeMatches` round
    /// trip; `OVD2`'s own proof exercises it from the other side).
    pub listen_for_hello: bool,
}

impl Default for ProbeSpec {
    fn default() -> Self {
        Self {
            types: Vec::new(),
            scopes: Vec::new(),
            match_by: MatchRule::default(),
            onvif_only: true,
            interface: Interface::All,
            window: Duration::from_secs(5),
            quiet_after: Duration::from_millis(1500),
            max_devices: MAX_DEVICES,
            ttl: DEFAULT_TTL,
            listen_for_hello: false,
        }
    }
}

/// How many times a `Probe` is sent on each interface, and the jitter range
/// between sends: the OASIS WS-Discovery 1.1 UDP repeat schedule, which
/// Home Assistant's `WSDiscovery` client also follows.
const PROBE_REPEATS: u32 = 3;
const JITTER_MIN_MS: u64 = 50;
const JITTER_MAX_MS: u64 = 250;

/// The WS-Discovery `Probe` client.
pub struct Probe;

impl Probe {
    /// Runs one probe and returns the devices found, merged and bounded.
    /// Never fails on finding nothing: [`ProbeError`] is only for not being
    /// able to send at all.
    pub async fn run(spec: &ProbeSpec) -> Result<Vec<Found>, ProbeError> {
        let addresses = sending_addresses_v4(&spec.interface).map_err(ProbeError::NoInterface)?;
        if addresses.is_empty() {
            return Err(ProbeError::NoInterface(DiscoverySocketError::Sender(std::io::Error::other(
                "the interface selection gave no address",
            ))));
        }

        let message_id = crate::random_message_id();
        let body =
            ProbeBody { types: spec.types.clone(), scopes: spec.scopes.clone(), match_by: spec.match_by.clone() };
        let wire = Datagram::probe(Dialect::V10, message_id.clone(), body).build().into_bytes();

        let mut senders = Vec::with_capacity(addresses.len());
        for ip in &addresses {
            match MulticastSender::bind_v4(*ip, spec.ttl) {
                Ok(s) => senders.push(Arc::new(s)),
                Err(error) => tracing::debug!(%ip, %error, "wsd: a probe sender could not be bound on this interface"),
            }
        }
        if senders.is_empty() {
            return Err(ProbeError::NoInterface(DiscoverySocketError::Sender(std::io::Error::other(
                "every selected interface refused a sender",
            ))));
        }

        let (tx, mut rx) = mpsc::channel(256);
        for sender in &senders {
            let sender = Arc::clone(sender);
            let tx = tx.clone();
            tokio::spawn(async move { read_sender_loop(sender, tx).await });
        }
        if spec.listen_for_hello
            && let Ok(mut listener) = DiscoveryListener::bind(spec.interface.clone()).await
        {
            let tx = tx.clone();
            tokio::spawn(async move {
                while let Ok(received) = listener.recv().await {
                    if tx.send(received).await.is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);

        let group = SocketAddr::V4(SocketAddrV4::new(WSD_GROUP_V4, WSD_PORT));
        for i in 0..PROBE_REPEATS {
            for sender in &senders {
                if let Err(error) = sender.send_to(&wire, group).await {
                    tracing::debug!(interface = %sender.interface(), %error, "wsd: sending the probe failed");
                }
            }
            if i + 1 < PROBE_REPEATS {
                let jitter = fastrand::u64(JITTER_MIN_MS..=JITTER_MAX_MS);
                tokio::time::sleep(Duration::from_millis(jitter)).await;
            }
        }

        let mut collector = Collector::new();
        let deadline = tokio::time::Instant::now() + spec.window;
        loop {
            if collector.len() >= spec.max_devices.min(MAX_DEVICES) {
                break;
            }
            let quiet = tokio::time::sleep(spec.quiet_after);
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => break,
                () = quiet, if !collector.is_empty() => break,
                received = rx.recv() => {
                    let Some(received) = received else { break };
                    fold_in(&mut collector, &received, &message_id, spec);
                }
            }
        }
        Ok(collector.into_devices())
    }
}

async fn read_sender_loop(sender: Arc<MulticastSender>, tx: mpsc::Sender<crate::socket::Received>) {
    let mut buf = vec![0u8; MAX_DATAGRAM];
    while let Ok((n, from)) = sender.recv(&mut buf).await {
        let data = buf.get(..n).unwrap_or_default().to_vec();
        if tx.send(crate::socket::Received { data, from }).await.is_err() {
            break;
        }
    }
}

/// Whether a match is an ONVIF device by what it says about itself.
pub(crate) fn fold_in(
    collector: &mut Collector,
    received: &crate::socket::Received,
    message_id: &str,
    spec: &ProbeSpec,
) {
    let Ok(datagram) = Datagram::parse(&received.data) else { return };
    let targets: &[Target] = match (&datagram.header.relates_to, &datagram.message) {
        // Not our probe's answer: a stale repeat of an earlier run, or a
        // spoofed one. Ignored, never merged in.
        (Some(id), _) if id != message_id => return,
        (Some(_), Message::ProbeMatches(all)) => all,
        (None, Message::Hello(target)) if spec.listen_for_hello => std::slice::from_ref(target),
        _ => return,
    };
    let scope = link_local_scope(received.from.ip());
    for target in targets {
        // go2rtc keeps any datagram whose text contains `onvif`; an ONVIF
        // type or scope is asked for instead (D236).
        if spec.onvif_only && !DiscoveredDevice::from_target(target).is_onvif() {
            continue;
        }
        collector.add(target, received.from, scope);
    }
}

/// The IPv6 zone id to stamp a scope-less link-local `XAddrs` with: the only
/// one that could plausibly have delivered this datagram is the interface
/// it arrived on, when the system reports it (`SocketAddr::V6`'s own
/// `scope_id` on the receiving socket is the usual source; this is a
/// best-effort fallback and it is fine for this to say `None` since
/// the collector then leaves the address out).
fn link_local_scope(_from: IpAddr) -> Option<u32> {
    None
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
