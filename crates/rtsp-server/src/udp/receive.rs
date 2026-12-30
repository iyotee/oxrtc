//! The receiver reports a publisher over UDP is sent: an empty one per track
//! at `RECORD`, then one every few seconds per track, from the RTCP socket to the RTCP port the publisher announced,
//! with the loss and jitter this server really measured (FFmpeg and gortsplib
//! adapt to them, and a publisher that hears nothing back cannot tell a dead
//! server from a lossy path).
//!
//! What is sent goes only to the address of the publisher's TCP connection and
//! the port it named: a client that names a victim's port makes this server
//! send that victim one small report per track at `RECORD` and every few
//! seconds, which is all a registered port can ever receive.

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use oxrtc_core::CancellationToken;

use super::Mux;
use super::inbound::TrackIn;
use super::rtcp::{opening_report, receiver_report};
use super::send::target;

/// How often a report is sent (RFC 3550 6.2 and MediaMTX: 5 s).
pub(crate) const INTERVAL: Duration = Duration::from_secs(5);

/// A track to report on and where its publisher listens.
pub(crate) struct Reported {
    pub(crate) track: Arc<TrackIn>,
    pub(crate) ip: IpAddr,
    pub(crate) rtcp_port: u16,
}

/// Starts the task that reports on `tracks` every [`INTERVAL`] until `cancel`.
pub(crate) fn spawn_receiver_reports(mux: &Mux, tracks: Vec<Reported>, cancel: CancellationToken) {
    spawn_every(mux, tracks, cancel, INTERVAL);
}

/// [`spawn_receiver_reports`] with its own interval (the tests').
pub(crate) fn spawn_every(mux: &Mux, tracks: Vec<Reported>, cancel: CancellationToken, every: Duration) {
    let (rtcp, v6, counters) = (mux.rtcp.clone(), mux.v6, mux.counters.clone());
    let reporter = fastrand::u32(..);
    tokio::spawn(async move {
        let opening = opening_report(reporter);
        for reported in &tracks {
            // Not counted in `reports_sent`: it reports on nothing.
            let _ = rtcp.try_send_to(&opening, target(v6, reported.ip, reported.rtcp_port));
        }
        let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                _ = ticker.tick() => {}
            }
            let now = Instant::now();
            for reported in &tracks {
                let Some((source, block)) = reported.track.report(now) else { continue };
                let packet = receiver_report(reporter, source, &block);
                // Never waits: a report the system will not take now is the
                // next one's to replace.
                if rtcp.try_send_to(&packet, target(v6, reported.ip, reported.rtcp_port)).is_ok() {
                    counters.reports_sent.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    });
}
