//! The browser's microphone, from the offer to the speaker's line.
//!
//! The decision at answer time ([`decide`]): is there a speaker, may this
//! page talk to it, and can what the page sends reach it. The choice of
//! codec follows go2rtc where it works (the speaker's own G.711 passes
//! through untouched) and does better where go2rtc gives up ("codecs not
//! matched"): anything else the page sends goes to the speaker through the
//! hub's adapter, which turns Opus into whatever the speaker takes.
//!
//! The ingest ([`crate::mic_ingest`]) bounds what comes in; the task
//! ([`run`]) opens the speaker's line at the FIRST packet (a page that never
//! speaks holds no speaker) and ends with the session.

use std::sync::Arc;

use std::time::Instant;

use bytes::Bytes;
use oxrtc_core::{
    CancellationToken, Codec, ConsumerTag, PerIpLimit, PerIpPermit, Stream, TalkError, TalkFormat, TalkFrame, TalkWant,
};
use str0m::media::{MediaData, Mid};
use tokio::sync::{mpsc, watch};
use tracing::{debug, info};

use crate::mic_ingest::{Ingest, IngestStats};
use crate::mic_offer::{MicCodec, MicLine};

/// Packets waiting for the speaker's line to open (500 ms of 20 ms packets),
/// beyond which the newest are dropped: the line is a talker's, not a buffer.
pub const PENDING_PACKETS: usize = 25;

/// Where a session's microphone stands, for the page and the listings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicState {
    /// The line is answered; nothing has arrived, so no speaker is held.
    Waiting,
    /// A packet arrived and the speaker's line is being opened.
    Opening,
    /// The page's sound reaches the speaker, in this format.
    Active {
        /// The speaker's format (`pcma/8000`).
        speaker: String,
    },
    /// The speaker's line ended: taken over by another page, stopped, or the
    /// speaker went.
    Ended {
        /// Why, in words a page can show.
        reason: String,
    },
    /// The page cannot talk to this stream, and why.
    Unavailable {
        /// Why, in words a page can show.
        reason: String,
    },
}

impl MicState {
    /// `unavailable: <reason>`, `active`...: the page's one-line form.
    pub fn text(&self) -> String {
        match self {
            Self::Waiting => "idle".to_owned(),
            Self::Opening => "opening".to_owned(),
            Self::Active { .. } => "active".to_owned(),
            Self::Ended { reason } => format!("ended: {reason}"),
            Self::Unavailable { reason } => format!("unavailable: {reason}"),
        }
    }
}

/// What the answer made of the microphone line.
#[derive(Debug, Clone)]
pub enum MicOutcome {
    /// The line is received; `watch` follows it.
    Accepted {
        /// The codec the answer lists for it.
        codec: Codec,
        /// Its state, from now on.
        state: watch::Receiver<MicState>,
    },
    /// The line is refused, and why.
    Refused(String),
}

/// A codec as a talk format: what a frame of it is.
pub fn input_format(codec: Codec, clock_rate: u32, channels: u16) -> TalkFormat {
    TalkFormat::new(codec, clock_rate, channels)
}

/// What [`decide`] settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    /// The line.
    pub mid: Mid,
    /// The codec the answer keeps on it.
    pub codec: MicCodec,
    /// The speaker's format it is sent as.
    pub speaker: TalkFormat,
    /// Whether it needs the adapter (not the speaker's own sound).
    pub converted: bool,
    /// Whether the line is the viewer's own (a line that sends and receives:
    /// its codec list cannot be cut to one).
    pub shared: bool,
}

/// What the page's codecs and the speaker's formats make: the page's codec to
/// keep, and the speaker's format to send it as.
///
/// The speaker's own sound first, in the speaker's order (go2rtc's
/// parity: PCMA or PCMU of the page straight to a camera that takes them,
/// untouched, with no codec work at all); then, through `adapter`, the
/// page's first codec `convert` says can be turned into the speaker's first
/// format it can (the hub's adapter). `Err` says why nothing fits, with both lists.
pub fn choose(
    offered: &[MicCodec],
    speaker: &[TalkFormat],
    convert: &dyn Fn(&TalkFormat, &TalkFormat) -> bool,
) -> Result<(MicCodec, TalkFormat, bool), String> {
    let formats = |c: &MicCodec| input_format(c.codec, c.clock_rate, c.channels);
    for s in speaker {
        if let Some(c) = offered.iter().find(|c| formats(c).same_sound(s)) {
            return Ok((*c, s.clone(), false));
        }
    }
    // Opus first: the page's best sound, whatever order it listed.
    let mut order: Vec<&MicCodec> = offered.iter().collect();
    order.sort_by_key(|c| c.codec != Codec::Opus);
    for s in speaker {
        if let Some(c) = order.iter().find(|c| convert(&formats(c), s)) {
            return Ok((**c, s.clone(), true));
        }
    }
    let page: Vec<String> = offered.iter().map(|c| formats(c).name()).collect();
    let speaker: Vec<String> = speaker.iter().map(TalkFormat::name).collect();
    Err(format!(
        "no codec in common: the page sends {}, the speaker takes {}",
        if page.is_empty() { "none this server receives".to_owned() } else { page.join(", ") },
        speaker.join(", ")
    ))
}

/// Settles the offer's microphone line against `stream`: `Ok` when the page may
/// talk to it, `Err` with the reason when not. `off` is why microphones are
/// switched off, when they are.
pub async fn decide(
    stream: &Arc<Stream>,
    line: &MicLine,
    shared: bool,
    off: Option<&str>,
    cancel: CancellationToken,
) -> Result<Accepted, String> {
    if let Some(reason) = off {
        return Err(reason.to_owned());
    }
    if line.codecs.is_empty() {
        return Err(format!(
            "the page's microphone sends {}, which this server does not receive (Opus, PCMA and PCMU do)",
            if line.named.is_empty() { "no codec".to_owned() } else { line.named.join(", ") }
        ));
    }
    let probes = stream.talk_formats(cancel).await;
    if probes.is_empty() {
        return Err(format!("no speaker: no source of {} has one", stream.name()));
    }
    let mut errors: Vec<TalkError> = Vec::new();
    let mut mismatches: Vec<String> = Vec::new();
    for probe in probes {
        match probe.formats {
            Ok(formats) => {
                match choose(&line.codecs, &formats, &|input, speaker| stream.talk_can_convert(input, speaker)) {
                    Ok((codec, speaker, converted)) => {
                        return Ok(Accepted { mid: line.mid, codec, speaker, converted, shared });
                    }
                    Err(reason) => mismatches.push(reason),
                }
            }
            Err(error) => errors.push(error),
        }
    }
    if let Some(reason) = mismatches.into_iter().next() {
        return Err(reason);
    }
    // The error that says most: a refused login before an unreachable camera
    // before "no speaker".
    let rank = |e: &TalkError| match e {
        TalkError::Auth => 0,
        TalkError::Busy(_) | TalkError::Declined(_) => 1,
        TalkError::Unreachable(_) | TalkError::TimedOut(_) => 2,
        _ => 3,
    };
    Err(errors.into_iter().min_by_key(rank).map_or_else(|| "no speaker".to_owned(), |e| e.to_string()))
}

/// One packet for the speaker's line.
#[derive(Debug)]
pub struct Packet {
    /// The codec it is.
    pub format: TalkFormat,
    /// Its place in the codec's clock.
    pub frame: TalkFrame,
}

/// The sending half the session loop holds, and the state it publishes.
#[derive(Debug)]
pub struct MicSink {
    tx: mpsc::Sender<Packet>,
    state: watch::Sender<MicState>,
}

impl MicSink {
    /// Hands a packet to the task: `false` when the task has a full backlog
    /// (the speaker's line is not open yet) or has ended.
    pub fn push(&self, packet: Packet) -> bool {
        self.tx.try_send(packet).is_ok()
    }
}

/// The session's end of the microphone: what the session loop reads off the
/// `Rtc`, checks, and hands to the task that owns the speaker's line.
pub(crate) struct MicRx {
    mid: Mid,
    sink: MicSink,
    ingest: Ingest,
    /// Packets the task had no room for (the speaker's line not yet open).
    backlog_full: u64,
    /// Packets of a codec this server does not receive.
    other_codec: u64,
}

impl MicRx {
    pub(crate) fn new(mid: Mid, sink: MicSink) -> Self {
        Self { mid, sink, ingest: Ingest::new(), backlog_full: 0, other_codec: 0 }
    }

    /// The line's media id.
    pub(crate) fn mid(&self) -> Mid {
        self.mid
    }

    /// What the checks counted.
    pub(crate) fn stats(&self) -> IngestStats {
        self.ingest.stats()
    }

    /// Everything dropped: by the checks, by the backlog, by the codec.
    pub(crate) fn dropped(&self) -> u64 {
        let s = self.ingest.stats();
        s.oversize
            .saturating_add(s.too_fast)
            .saturating_add(s.malformed)
            .saturating_add(self.backlog_full)
            .saturating_add(self.other_codec)
    }

    /// One packet of the line, as str0m delivers it (depacketized, in order).
    pub(crate) fn media(&mut self, data: MediaData, now: Instant) {
        let spec = data.params.spec();
        let Some(codec) = crate::codecs::mic_codec(spec.codec, spec.clock_rate.get()) else {
            self.other_codec = self.other_codec.saturating_add(1);
            return;
        };
        let clock_rate = spec.clock_rate.get();
        let channels = spec.channels.map_or(1, u16::from);
        let Ok(taken) = self.ingest.check(now, codec, clock_rate, data.time.numer(), &data.data) else { return };
        let packet = Packet {
            format: input_format(codec, clock_rate, channels),
            frame: TalkFrame::new(taken.pts, Bytes::copy_from_slice(&data.data)),
        };
        if !self.sink.push(packet) {
            self.backlog_full = self.backlog_full.saturating_add(1);
        }
    }
}

/// Starts the task that owns the speaker's line for one session. It ends
/// when `cancel` fires or the sink is dropped, and frees the speaker within a
/// second of either.
///
/// `seat` is the page's place in the per-address bound (`talk.max_per_ip`):
/// taken with the first packet, kept until the line ends, so a page that
/// never speaks counts nothing. `None` (an address that is not known) is not
/// bounded.
pub fn start(
    stream: Arc<Stream>,
    tag: ConsumerTag,
    cancel: CancellationToken,
    seat: Option<(PerIpLimit, std::net::IpAddr)>,
) -> (MicSink, watch::Receiver<MicState>) {
    let (tx, rx) = mpsc::channel(PENDING_PACKETS);
    let (state, watching) = watch::channel(MicState::Waiting);
    let sink = MicSink { tx, state };
    let publisher = sink.state.clone();
    tokio::spawn(run(stream, tag, rx, publisher, cancel, seat));
    (sink, watching)
}

/// The page's place among the pages of its address, or why there is none.
fn take_seat(seat: Option<&(PerIpLimit, std::net::IpAddr)>) -> Result<Option<PerIpPermit>, String> {
    let Some((limit, ip)) = seat else { return Ok(None) };
    limit
        .try_acquire(*ip)
        .map(Some)
        .ok_or_else(|| format!("too many microphones from your address (talk.max_per_ip {})", limit.max_per_ip()))
}

/// Reads and drops what a page keeps sending once its line cannot be
/// served: the session's own queue never fills.
async fn drain(rx: &mut mpsc::Receiver<Packet>, cancel: &CancellationToken) {
    while tokio::select! { () = cancel.cancelled() => None, p = rx.recv() => p }.is_some() {}
}

async fn run(
    stream: Arc<Stream>,
    tag: ConsumerTag,
    mut rx: mpsc::Receiver<Packet>,
    state: watch::Sender<MicState>,
    cancel: CancellationToken,
    seat: Option<(PerIpLimit, std::net::IpAddr)>,
) {
    let first = tokio::select! {
        () = cancel.cancelled() => return,
        packet = rx.recv() => match packet {
            Some(packet) => packet,
            None => return,
        },
    };
    let _seat = match take_seat(seat.as_ref()) {
        Ok(seat) => seat,
        Err(reason) => {
            info!(stream = stream.name(), %reason, "a page's microphone is refused");
            state.send_replace(MicState::Unavailable { reason });
            drain(&mut rx, &cancel).await;
            return;
        }
    };
    state.send_replace(MicState::Opening);
    let want = TalkWant::live(vec![first.format.clone()]);
    let opened = tokio::select! {
        () = cancel.cancelled() => return,
        opened = stream.open_talk(want, tag) => opened,
    };
    let handle = match opened {
        Ok(handle) => handle,
        Err(error) => {
            let reason = error.to_string();
            info!(stream = stream.name(), %reason, "a page's microphone cannot reach the speaker");
            state.send_replace(MicState::Unavailable { reason });
            drain(&mut rx, &cancel).await;
            return;
        }
    };
    state.send_replace(MicState::Active { speaker: handle.speaker_format().name() });
    debug!(stream = stream.name(), speaker = %handle.speaker_format(), "a page's microphone reaches the speaker");
    if handle.send(first.frame).is_err() {
        state.send_replace(MicState::Ended { reason: end_reason(&handle) });
        return;
    }
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            ended = handle.ended() => {
                state.send_replace(MicState::Ended { reason: ended.to_string() });
                return;
            }
            packet = rx.recv() => match packet {
                Some(packet) => {
                    if handle.send(packet.frame).is_err() {
                        state.send_replace(MicState::Ended { reason: end_reason(&handle) });
                        return;
                    }
                }
                None => break,
            },
        }
    }
    state.send_replace(MicState::Ended { reason: "the page hung up".to_owned() });
}

fn end_reason(handle: &oxrtc_core::TalkHandle) -> String {
    handle.end_reason().map_or_else(|| "stopped".to_owned(), |e| e.to_string())
}

#[cfg(test)]
#[path = "mic_tests.rs"]
mod tests;
