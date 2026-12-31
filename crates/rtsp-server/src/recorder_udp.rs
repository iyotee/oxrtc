//! The UDP half of a publishing session: the ports its client sends from,
//! the queue its datagrams wait in, the report it is sent every few seconds,
//! and the reordering that puts what UDP swapped back in sequence.
//!
//! One per session, made by the first `SETUP` that chose UDP. Dropping it
//! (the session ended, however it did) leaves the table of the shared sockets
//! and stops the reports: no port stays reserved for a publisher that is gone.

use std::net::IpAddr;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxrtc_core::CancellationToken;
use oxrtc_depacketize::Reorder;
use rtsp_types::StatusCode;
use tokio::sync::mpsc;

use crate::udp::{
    Datagram, INBOUND_QUEUE, Mux, Refused, Registration, Reported, SenderInfo, TrackIn, Uplink, spawn_receiver_reports,
};

/// Most tracks one publication sets up over UDP.
const MAX_TRACKS: usize = 16;

/// How many packets of a track the reorder buffer holds (a keyframe of a
/// camera over a lossy link, not more) and for how long: a gap that nothing
/// fills in this time is given up, so a lost packet costs a picture and
/// never more than this much delay.
pub(crate) const REORDER_PACKETS: usize = 64;
pub(crate) const REORDER_WINDOW: Duration = Duration::from_millis(100);

/// A publisher that sends nothing for this long has ended, whatever its
/// control connection still does (MediaMTX closes a UDP publisher at its
/// read timeout, 10 s).
pub(crate) const SILENCE: Duration = Duration::from_secs(10);

pub(crate) struct PublisherLeg {
    mux: Arc<Mux>,
    uplink: Arc<Uplink>,
    tx: mpsc::Sender<Datagram>,
    rx: mpsc::Receiver<Datagram>,
    registered: Vec<Registration>,
    reported: Vec<Reported>,
    reports: CancellationToken,
    started: bool,
    /// One buffer per carried track, by position in the publication.
    reorder: Vec<Reorder>,
}

impl PublisherLeg {
    pub(crate) fn new(mux: Arc<Mux>) -> Self {
        let (tx, rx) = mpsc::channel(INBOUND_QUEUE);
        Self {
            mux,
            uplink: Uplink::new(),
            tx,
            rx,
            registered: Vec::new(),
            reported: Vec::new(),
            reports: CancellationToken::new(),
            started: false,
            reorder: Vec::new(),
        }
    }

    /// Sets up one track: the publisher at `ip` sends from `ports` (RTP, RTCP).
    /// `carried` is the track's position in the publication and its clock
    /// rate, `None` for a media this server does not carry (heard and let go).
    /// The status is what to answer when it cannot be.
    pub(crate) fn setup(
        &mut self,
        ip: IpAddr,
        ports: (u16, u16),
        carried: Option<(usize, NonZeroU32)>,
    ) -> Result<(), StatusCode> {
        if self.registered.len() >= MAX_TRACKS {
            return Err(StatusCode::BadRequest);
        }
        let track =
            carried.map(|(position, clock)| TrackIn::new(self.uplink.clone(), position, self.tx.clone(), clock));
        match self.mux.register_publisher(ip, ports, track.clone()) {
            Ok(registration) => self.registered.push(registration),
            Err(Refused::InUse) => {
                tracing::debug!("rtsp: SETUP refused, another session uses these UDP ports");
                return Err(StatusCode::BadRequest);
            }
            Err(Refused::Full) => return Err(StatusCode::ServiceUnavailable),
        }
        if let Some(track) = track {
            self.reported.push(Reported { track, ip, rtcp_port: ports.1 });
            self.reorder.push(Reorder::new(REORDER_PACKETS, REORDER_WINDOW));
        }
        Ok(())
    }

    /// Whether no track was set up: a `SETUP` that was refused leaves no leg.
    pub(crate) fn is_empty(&self) -> bool {
        self.registered.is_empty()
    }

    /// From `RECORD` on: the receiver reports start.
    pub(crate) fn start(&mut self) {
        if std::mem::replace(&mut self.started, true) {
            return;
        }
        let tracks = self
            .reported
            .iter()
            .map(|r| Reported { track: r.track.clone(), ip: r.ip, rtcp_port: r.rtcp_port })
            .collect();
        spawn_receiver_reports(&self.mux, tracks, self.reports.clone());
    }

    /// The next datagram of any track; pending while the queue is empty.
    pub(crate) async fn next(&mut self) -> Option<Datagram> {
        self.rx.recv().await
    }

    /// The reorder buffer of the track at `position`.
    pub(crate) fn reorder(&mut self, position: usize) -> Option<&mut Reorder> {
        self.reorder.get_mut(position)
    }

    /// When the oldest packet held by any buffer must be let go.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.reorder.iter().filter_map(Reorder::deadline).min()
    }

    pub(crate) fn buffers(&mut self) -> impl Iterator<Item = (usize, &mut Reorder)> {
        self.reorder.iter_mut().enumerate()
    }

    /// When the publisher was last heard on UDP.
    pub(crate) fn last_heard(&self) -> Option<Instant> {
        self.uplink.last_heard()
    }

    /// The last sender report of the track at `position`, if one came.
    pub(crate) fn sender(&self, position: usize) -> Option<SenderInfo> {
        self.reported.get(position)?.track.sender()
    }

    pub(crate) fn goodbye(&self) -> CancellationToken {
        self.uplink.bye.clone()
    }
}

impl Drop for PublisherLeg {
    fn drop(&mut self) {
        self.reports.cancel();
        for reported in &self.reported {
            let (received, expected) = reported.track.counts();
            tracing::debug!(received, expected, "rtsp: UDP publisher ended");
        }
    }
}
