//! One publisher's session: its `Rtc` driven by the server's shared socket,
//! its media handed to the stream it holds, and the end of either.
//!
//! The session ends on: a DELETE or the server's stop (`session.cancel`), the
//! publication taken away (another publisher replaced it, an operator kicked
//! it, the stream was removed: [`PublishLease::closed`]), the handshake not
//! done in time, the peer silent for `session_idle_timeout`, str0m's own end
//! (ICE disconnected, DTLS closed), or the publisher over its rate for too long.
//! The lease is dropped first, so the stream's readers are told at once.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use oxrtc_core::PublishLease;
use str0m::Output;
use str0m::media::Mid;
use str0m::net::Transmit;
use tracing::{info, warn};

use super::feed::{Feed, State, drive, refresh, want_pictures};
use super::limits::Place;
use super::rate::Rate;
use super::stats::Publication;
use crate::client::frames::Publisher;
use crate::registry::Session;
use crate::server::Shared;
use crate::session::Peer;
use crate::socket::send;

/// Outputs drained when a session closes (RTCP BYE, DTLS close_notify).
const CLOSE_DRAIN: usize = 64;

/// Everything a publisher's session task owns.
pub(crate) struct Run {
    pub(crate) shared: Arc<Shared>,
    pub(crate) session: Arc<Session>,
    pub(crate) lease: PublishLease,
    pub(crate) publisher: Publisher,
    /// The media lines that carry a picture.
    pub(crate) videos: Vec<Mid>,
    /// How many lines carry a track.
    pub(crate) lines: usize,
    pub(crate) rate: Rate,
    /// What the listing reads of it.
    pub(crate) publication: Arc<Publication>,
    /// Its place among the publishers, given back when the task ends.
    pub(crate) place: Place,
}

/// Removes the session from the registry however its task ends.
struct Unregister(Arc<Shared>, u64);

impl Drop for Unregister {
    fn drop(&mut self) {
        self.0.unregister(self.1);
    }
}

pub(crate) async fn run(run: Run) {
    let Run { shared, session, lease, mut publisher, videos, lines, mut rate, publication, place } = run;
    let _unregister = Unregister(shared.clone(), session.id);
    publisher.expect(lines);
    let settings = shared.config.publish.clone();
    let idle = shared.config.session_idle_timeout;
    let began = Instant::now();
    let mut requests = lease.sink().keyframe_requests();
    let mut state = State::new(began);
    let mut transmits: Vec<Transmit> = Vec::new();
    let reason: String = loop {
        let now = Instant::now();
        let (step, last_rx) = {
            let mut peer = session.peer();
            let Peer { rtc, last_rx, .. } = &mut *peer;
            let mut feed =
                Feed { publisher: &mut publisher, publication: &publication, videos: &videos, rate: &mut rate };
            let step = drive(rtc, &mut state, &mut feed, &mut transmits);
            (step, *last_rx)
        };
        send(&shared, &session.candidates, &mut transmits).await;
        let next = match step {
            Ok(next) => next,
            Err(reason) => break reason,
        };
        publisher.tick(now);
        // A session that never connected has the handshake's deadline alone,
        // which the file may set past the silence of a connected one.
        let idle_at = last_rx + idle;
        if state.connected.is_some() && now >= idle_at {
            break "idle timeout".into();
        }
        let handshake_at = began + settings.handshake_timeout;
        if state.connected.is_none() && now >= handshake_at {
            break format!("ICE and DTLS did not connect within {} s", settings.handshake_timeout.as_secs());
        }
        let mut wake_at = next.min(if state.connected.is_some() { idle_at } else { handshake_at });
        for own in [publisher.deadline(), state.keyframes.next_due()].into_iter().flatten() {
            wake_at = wake_at.min(own);
        }
        let wake_at = tokio::time::Instant::from_std(wake_at.max(now));
        tokio::select! {
            biased;
            () = session.cancel.cancelled() => break "cancelled".into(),
            closed = lease.closed() => break format!("the publication ended: {closed}"),
            Some(()) = requests.next() => {
                let mut peer = session.peer();
                let feed = Feed { publisher: &mut publisher, publication: &publication, videos: &videos, rate: &mut rate };
                want_pictures(&mut peer.rtc, &mut state, &feed, Instant::now(), true);
            }
            () = session.wake.notified() => {}
            () = tokio::time::sleep_until(wake_at) => {}
        }
    };
    // The readers are told first, then the session goes from the tables.
    drop(lease);
    // The place first: `retire` is what a `DELETE` waits for, and once it has returned a new
    // publisher must find the place free.
    drop(place);
    shared.retire(session.id);
    {
        let mut peer = session.peer();
        let _ = peer.rtc.close();
        for _ in 0..CLOSE_DRAIN {
            match peer.rtc.poll_output() {
                Ok(Output::Transmit(transmit)) => transmits.push(transmit),
                Ok(Output::Event(_)) => {}
                Ok(Output::Timeout(_)) | Err(_) => break,
            }
        }
    }
    send(&shared, &session.candidates, &mut transmits).await;
    let published = publisher.stats();
    {
        let feed = Feed { publisher: &mut publisher, publication: &publication, videos: &videos, rate: &mut rate };
        refresh(&mut state, &feed, Instant::now());
    }
    let counted = &publication.shared;
    let heard = session.peer().heard;
    if !heard && state.connected.is_none() && crate::unreached::warn_now(Instant::now()) {
        warn!(
            session = session.id,
            port = shared.local.port(),
            "no packet from the publisher ever reached this server: a firewall between them, or an answer's \
             candidates the publisher cannot reach (webrtc.candidates, webrtc.listen); said at most once a minute"
        );
    }
    let reason = crate::unreached::reason(reason, state.connected.is_some(), heard);
    info!(
        session = session.id,
        %reason,
        frames = published.frames,
        bytes = published.bytes,
        dropped = published.dropped,
        refused = published.refused,
        packets = counted.packets.load(Ordering::Relaxed),
        lost = counted.lost.load(Ordering::Relaxed),
        rate_dropped = rate.dropped,
        keyframe_requests = counted.pli_sent.load(Ordering::Relaxed),
        full_intra_requests = counted.fir_sent.load(Ordering::Relaxed),
        oversize = published.oversize,
        track_changes = published.reannounced,
        "webrtc publisher session ended"
    );
}
