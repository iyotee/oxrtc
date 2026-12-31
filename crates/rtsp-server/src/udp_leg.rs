//! The UDP half of a reading session: the ports its client listens on, the
//! queue and paced sender that feed them, and what the client reports back.
//!
//! One per session, made by the first `SETUP` that chose UDP. Dropping it
//! (the session ended, however it did) leaves the table of the shared sockets
//! and stops the sender: no port stays reserved for a client that is gone.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use oxrtc_core::CancellationToken;
use rtsp_types::StatusCode;

use crate::outbox::{self, Outbox, QUEUE_BYTES, QUEUE_ITEMS};
use crate::packetize::Packetizer;
use crate::udp::{Destination, Mux, Refused, Registration, Session, spawn_sender};

/// Most tracks one session sets up over UDP (the packetizers are named by
/// a `u8` channel pair each).
const MAX_TRACKS: usize = 16;

pub(crate) struct UdpLeg {
    mux: Arc<Mux>,
    session: Arc<Session>,
    registered: Vec<Registration>,
    destinations: Vec<Destination>,
    /// The sender's queue, from `PLAY` on.
    out: Option<Outbox>,
}

impl UdpLeg {
    pub(crate) fn new(mux: Arc<Mux>) -> Self {
        Self { mux, session: Session::new(), registered: Vec::new(), destinations: Vec::new(), out: None }
    }

    /// Sets up one track: the client at `ip` listens on `ports` (RTP, RTCP);
    /// the packetizer writes it on `channels`. The status is what to answer
    /// when it cannot be.
    pub(crate) fn setup(
        &mut self,
        ip: IpAddr,
        ports: (u16, u16),
        packetizer: &Packetizer,
        channels: (u8, u8),
    ) -> Result<(), StatusCode> {
        if self.registered.len() >= MAX_TRACKS {
            return Err(StatusCode::BadRequest);
        }
        match self.mux.register(ip, ports, packetizer.ssrc(), &self.session) {
            Ok(registration) => self.registered.push(registration),
            Err(Refused::InUse) => {
                tracing::debug!("rtsp: SETUP refused, another session listens on these UDP ports");
                return Err(StatusCode::BadRequest);
            }
            Err(Refused::Full) => return Err(StatusCode::ServiceUnavailable),
        }
        self.destinations.push(Destination { rtp_channel: channels.0, rtcp_channel: channels.1, ip, ports });
        Ok(())
    }

    /// Whether no track was set up: a `SETUP` that was refused leaves no leg.
    pub(crate) fn is_empty(&self) -> bool {
        self.registered.is_empty()
    }

    /// Starts sending: the queue, and the task that paces it out.
    pub(crate) fn start(&mut self) {
        if self.out.is_some() {
            return;
        }
        let (out, inbox) = outbox::outbox(QUEUE_ITEMS, QUEUE_BYTES);
        spawn_sender(&self.mux, inbox, self.destinations.clone());
        self.out = Some(out);
    }

    /// Where the frames of a playing session are queued.
    pub(crate) fn outbox(&self) -> Option<&Outbox> {
        self.out.as_ref()
    }

    pub(crate) fn last_report(&self) -> Option<Instant> {
        self.session.last_report()
    }

    pub(crate) fn goodbye(&self) -> CancellationToken {
        self.session.bye.clone()
    }
}

impl Drop for UdpLeg {
    fn drop(&mut self) {
        let stats = self.session.stats();
        tracing::debug!(
            reports = stats.reports,
            fraction_lost = stats.fraction_lost,
            cumulative_lost = stats.cumulative_lost,
            jitter = stats.jitter,
            "rtsp: UDP reader ended"
        );
    }
}
