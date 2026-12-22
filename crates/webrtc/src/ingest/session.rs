//! One publisher's session: its `Rtc` driven by the server's shared socket,
//! its media handed to the stream it holds, and the end of either.
//!
//! The session ends on: a DELETE or the server's stop (`session.cancel`), the
//! publication taken away (another publisher replaced it, an operator kicked
//! it, the stream was removed: [`PublishLease::closed`]), the handshake not
//! done in time, the peer silent for `session_idle_timeout`, str0m's own end
//! (ICE disconnected, DTLS closed), or the publisher over its rate for too long.
//! The lease is dropped first, so the stream's readers are told at once.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use oxrtc_core::PublishLease;
use str0m::media::{KeyframeRequestKind, MediaData, MediaKind as RtcKind, Mid};
use str0m::net::Transmit;
use str0m::{Event, IceConnectionState, Input, Output, Rtc, RtcError};
use tracing::{debug, info, warn};

use super::limits::Place;
use super::rate::{Rate, Verdict};
use crate::client::frames::{Incoming, Publisher};
use crate::client::keyframe::Keyframes;
use crate::client::timing::Report;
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
    /// Its place among the publishers, given back when the task ends.
    pub(crate) place: Place,
}

/// What the session counted.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Counters {
    pub(crate) packets: u64,
    pub(crate) bytes: u64,
    pub(crate) lost: u64,
    pub(crate) plis: u64,
    pub(crate) firs: u64,
}

pub(crate) struct State {
    connected: Option<Instant>,
    /// When each picture not started is asked for next, shared with the pulled source (D176).
    keyframes: Keyframes,
    last_seq: HashMap<Mid, u64>,
    counters: Counters,
}

/// Removes the session from the registry however its task ends.
struct Unregister(Arc<Shared>, u64);

impl Drop for Unregister {
    fn drop(&mut self) {
        self.0.unregister(self.1);
    }
}

pub(crate) async fn run(run: Run) {
    let Run { shared, session, lease, mut publisher, videos, lines, mut rate, place } = run;
    let _unregister = Unregister(shared.clone(), session.id);
    publisher.expect(lines);
    let settings = shared.config.publish.clone();
    let idle = shared.config.session_idle_timeout;
    let began = Instant::now();
    let mut requests = lease.sink().keyframe_requests();
    let mut state = State {
        connected: None,
        keyframes: Keyframes::default(),
        last_seq: HashMap::new(),
        counters: Counters::default(),
    };
    let mut transmits: Vec<Transmit> = Vec::new();
    let reason: String = loop {
        let now = Instant::now();
        let (step, last_rx) = {
            let mut peer = session.peer();
            let Peer { rtc, last_rx, .. } = &mut *peer;
            let step = drive(rtc, &mut state, &mut publisher, &videos, &mut rate, &mut transmits);
            (step, *last_rx)
        };
        send(&shared, &session.candidates, &mut transmits).await;
        let next = match step {
            Ok(next) => next,
            Err(reason) => break reason,
        };
        publisher.tick(now);
        let idle_at = last_rx + idle;
        if now >= idle_at {
            break "idle timeout".into();
        }
        let handshake_at = began + settings.handshake_timeout;
        if state.connected.is_none() && now >= handshake_at {
            break format!("ICE and DTLS did not connect within {} s", settings.handshake_timeout.as_secs());
        }
        let mut wake_at = next.min(idle_at);
        if state.connected.is_none() {
            wake_at = wake_at.min(handshake_at);
        }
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
                want_pictures(&mut peer.rtc, &mut state, &videos, Instant::now(), true);
            }
            () = session.wake.notified() => {}
            () = tokio::time::sleep_until(wake_at) => {}
        }
    };
    // The readers are told first, then the session goes from the tables.
    drop(lease);
    shared.retire(session.id);
    // The place is given back with the session: a `DELETE` that returned has freed it.
    drop(place);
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
        packets = state.counters.packets,
        lost = state.counters.lost,
        rate_dropped = rate.dropped,
        keyframe_requests = state.counters.plis,
        full_intra_requests = state.counters.firs,
        "webrtc publisher session ended"
    );
}

/// Advances the `Rtc` to now, hands it what the peer sent to the publisher
/// end, and collects what it has to send. Returns when it next needs the
/// clock, or why the session is over.
fn drive(
    rtc: &mut Rtc,
    state: &mut State,
    publisher: &mut Publisher,
    videos: &[Mid],
    rate: &mut Rate,
    transmits: &mut Vec<Transmit>,
) -> Result<Instant, String> {
    let now = Instant::now();
    rtc.handle_input(Input::Timeout(now)).map_err(|e| e.to_string())?;
    loop {
        match rtc.poll_output().map_err(|e| e.to_string())? {
            Output::Timeout(at) => {
                if state.keyframes.next_due().is_some_and(|due| now >= due) {
                    ask_for_pictures(rtc, state, videos, now);
                }
                if !rtc.is_alive() {
                    return Err("closed".into());
                }
                return Ok(at);
            }
            Output::Transmit(transmit) => transmits.push(transmit),
            Output::Event(event) => match event {
                Event::Connected => {
                    debug!("ice and dtls connected");
                    state.connected.get_or_insert(now);
                    want_pictures(rtc, state, videos, now, false);
                }
                Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                    return Err("ice disconnected".into());
                }
                Event::Closed => return Err("closed by the peer".into()),
                Event::MediaData(data) => media(&data, state, publisher, rate, now)?,
                _ => {}
            },
        }
    }
}

/// One reassembled unit from the peer, to the stream's tracks.
fn media(
    data: &MediaData,
    state: &mut State,
    publisher: &mut Publisher,
    rate: &mut Rate,
    now: Instant,
) -> Result<(), String> {
    let spec = data.params.spec();
    let (first, last) = (**data.seq_range.start(), **data.seq_range.end());
    let missing = match state.last_seq.insert(data.mid, last) {
        Some(before) if first > before.saturating_add(1) && first - before < 1 << 15 => first - before - 1,
        _ => 0,
    };
    state.counters.packets = state.counters.packets.saturating_add(last.saturating_sub(first).saturating_add(1));
    state.counters.lost = state.counters.lost.saturating_add(missing);
    match rate.take(now, data.data.len()) {
        Verdict::Taken => {}
        // What is over the rate is not published; a picture that lost a unit
        // needs its next keyframe, which the publisher's gate asks for.
        Verdict::Dropped => {
            if spec.codec.is_video() {
                state.keyframes.want(data.mid, now);
            }
            return Ok(());
        }
        Verdict::Cut => return Err("the publisher stayed over webrtc.publish_max_mbps".into()),
    }
    state.counters.bytes = state.counters.bytes.saturating_add(data.data.len() as u64);
    let unit = Incoming {
        mid: data.mid,
        codec: spec.codec,
        clock_rate: spec.clock_rate.get(),
        channels: u16::from(spec.channels.unwrap_or(1)),
        time: data.time.numer(),
        at: data.network_time,
        contiguous: data.contiguous && missing == 0,
        keyframe: data.is_keyframe(),
        sender: data.last_sender_info.as_ref().map(|info| Report {
            ntp: info.ntp_time,
            rtp: u32::try_from(info.rtp_time.numer() & u64::from(u32::MAX)).unwrap_or(0),
        }),
        data: &data.data,
    };
    let video = spec.codec.is_video();
    if publisher.push(&unit, now).keyframe_wanted && video {
        state.keyframes.want(data.mid, now);
    } else if video && !publisher.video_waiting(data.mid) {
        state.keyframes.done(data.mid);
    }
    Ok(())
}

/// A picture is wanted on every video line: the session connected, or a
/// reader asked (`hurry` puts the request ahead of the schedule, within the
/// rate bound of [`crate::client::keyframe`]).
pub(crate) fn want_pictures(rtc: &mut Rtc, state: &mut State, videos: &[Mid], now: Instant, hurry: bool) {
    for mid in videos {
        if rtc.media(*mid).is_none_or(|m| m.kind() != RtcKind::Video) {
            continue;
        }
        if hurry {
            state.keyframes.hurry(*mid, now);
        } else {
            state.keyframes.want(*mid, now);
        }
    }
    ask_for_pictures(rtc, state, videos, now);
}

/// Sends the requests that are due: a PLI, or a FIR where the answer
/// negotiated one and the schedule says so (the pulled source's schedule).
fn ask_for_pictures(rtc: &mut Rtc, state: &mut State, videos: &[Mid], now: Instant) {
    for mid in videos {
        let Some(mut writer) = rtc.writer(*mid) else { continue };
        let fir = writer.is_request_keyframe_possible(KeyframeRequestKind::Fir);
        let Some(kind) = state.keyframes.take(*mid, now, fir) else { continue };
        match writer.request_keyframe(None, kind) {
            Ok(()) => match kind {
                KeyframeRequestKind::Pli => state.counters.plis = state.counters.plis.saturating_add(1),
                KeyframeRequestKind::Fir => state.counters.firs = state.counters.firs.saturating_add(1),
            },
            // The peer's stream is known from its first packet: until then
            // there is no SSRC to ask about.
            Err(RtcError::NoReceiverSource(_)) => state.keyframes.unsent(*mid, now),
            // Not negotiated for this line: the line is not asked again.
            Err(_) => state.keyframes.done(*mid),
        }
    }
}
