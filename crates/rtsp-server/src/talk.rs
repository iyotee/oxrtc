//! A client that talks: the back channel of a reading session (ONVIF Streaming
//! Specification 5.3).
//!
//! `DESCRIBE` with `Require: www.onvif.org/ver20/backchannel` (or go2rtc's
//! `?backchannel=1`) is answered with the stream's speaker formats as
//! `a=sendonly` audio lines (`talk_sdp.rs`); `SETUP` of one chooses it and the
//! channels the client's RTP will travel in; once `PLAY` is answered the first
//! packet opens the line ([`Stream::open_talk`]: a session of its own on the
//! camera, never the one that reads it), and every packet after goes in as a
//! [`TalkFrame`]. The line ends with the connection, and the connection ends
//! with the line: a speaker that took it over, hung up or ran out its time
//! closes the client's connection as a camera would.
//!
//! Nothing here waits on the camera: the line is opened by a task of its own
//! while the packets that arrive meanwhile are kept (a second of them at
//! most), and a line that cannot keep up loses its oldest frames in the core.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use oxrtc_core::{ConsumerTag, Hub, Stream, TalkError, TalkFormat, TalkFrame, TalkHandle, TalkWant};
use rtsp_types::StatusCode;
use rtsp_types::headers::{SESSION, TRANSPORT};
use tokio::task::JoinHandle;

use crate::Shared;
use crate::conn::{Reply, Req};
use crate::talk_rtp::{Cap, Clock, parse};
use crate::talk_sdp::MAX_LINES;
use crate::transport::{self, Role};
use crate::wire::reply;

/// Packets kept while the line opens: a second of 20 ms packets. A client
/// cannot make the server hold more than this while a camera is slow.
const MAX_PENDING: usize = 50;

/// Whether this server offers the back channel: `rtsp.allow_talk`, and the hub's talk limits do not turn it off.
pub(crate) fn enabled(shared: &Shared) -> bool {
    shared.config.allow_talk && shared.hub.limits().talk.max_total > 0
}

/// What the speakers of a stream take, as the lines of one description: the
/// formats the probes found, in the stream's order, each once, and then the
/// ones the hub's adapter can turn into any of them, at most [`MAX_LINES`].
pub(crate) async fn offered(stream: &Arc<Stream>, hub: &Hub) -> Vec<TalkFormat> {
    let timeout = hub.limits().talk.open_timeout;
    let cancel = oxrtc_core::CancellationToken::new();
    let probes = match tokio::time::timeout(timeout, stream.talk_formats(cancel.child_token())).await {
        Ok(probes) => probes,
        Err(_) => {
            cancel.cancel();
            return Vec::new();
        }
    };
    let mut speaker: Vec<TalkFormat> = Vec::new();
    for format in probes.into_iter().filter_map(|probe| probe.formats.ok()).flatten() {
        if !speaker.iter().any(|known| known.same_sound(&format)) {
            speaker.push(format);
        }
    }
    let mut lines = speaker.clone();
    if let Some(adapter) = hub.talk_adapter().cloned() {
        for name in ["opus/48000/2", "pcma/8000", "pcmu/8000"] {
            let Some(input) = TalkFormat::parse(name) else { continue };
            if !lines.iter().any(|known| known.same_sound(&input)) && speaker.iter().any(|s| adapter.accepts(&input, s))
            {
                lines.push(input);
            }
        }
    }
    lines.truncate(MAX_LINES);
    lines
}

/// The line the client set up.
struct Chosen {
    /// Its place among the lines offered.
    line: usize,
    /// The payload type its description gave it.
    payload_type: u8,
    /// The interleaved channels of its RTP and RTCP.
    channels: (u8, u8),
}

enum Link {
    /// No packet yet, or none since the line closed.
    Idle,
    /// The line is being opened; what arrived meanwhile waits.
    Opening {
        task: JoinHandle<Result<TalkHandle, TalkError>>,
        pending: VecDeque<TalkFrame>,
    },
    Open(Box<TalkHandle>),
}

/// The back channel of one reading session.
pub(crate) struct Talk {
    stream: Arc<Stream>,
    tag: ConsumerTag,
    lines: Vec<TalkFormat>,
    /// The control number of the first line (the tracks come before it).
    first_track: usize,
    chosen: Option<Chosen>,
    playing: bool,
    link: Link,
    clock: Clock,
    cap: Option<Cap>,
    packets: u64,
    dropped: u64,
    unreadable: u64,
}

impl Drop for Talk {
    fn drop(&mut self) {
        if let Link::Opening { task, .. } = &self.link {
            task.abort();
        }
        if self.packets > 0 {
            tracing::debug!(
                stream = self.stream.name(),
                packets = self.packets,
                dropped = self.dropped,
                unreadable = self.unreadable,
                "rtsp: talk over"
            );
        }
    }
}

impl Talk {
    pub(crate) fn new(stream: Arc<Stream>, tag: ConsumerTag, lines: Vec<TalkFormat>, first_track: usize) -> Self {
        Self {
            stream,
            tag,
            lines,
            first_track,
            chosen: None,
            playing: false,
            link: Link::Idle,
            clock: Clock::default(),
            cap: None,
            packets: 0,
            dropped: 0,
            unreadable: 0,
        }
    }

    /// The line a `SETUP` control number names.
    pub(crate) fn line_of(&self, track: usize) -> Option<usize> {
        track.checked_sub(self.first_track).filter(|line| *line < self.lines.len())
    }

    /// Whether a line was set up: `PLAY` is then valid with no track to read.
    pub(crate) fn is_set_up(&self) -> bool {
        self.chosen.is_some()
    }

    /// `SETUP` of line `line`: the client's RTP goes interleaved in this
    /// connection, as the specification has it; UDP is `461`.
    pub(crate) fn setup(
        &mut self,
        request: &Req,
        session: &str,
        shared: &Shared,
        line: usize,
        taken: &[(u8, u8)],
    ) -> Reply {
        let fail = |status| reply(request, status).build(Vec::new());
        let offers = match transport::offers(request) {
            Ok(Some(offers)) => offers,
            Ok(None) => return fail(StatusCode::UnsupportedTransport),
            Err(bad) => {
                tracing::debug!(why = bad.why(), "rtsp: back channel SETUP refused");
                return fail(StatusCode::BadRequest);
            }
        };
        let Some(offer) = transport::choose(&offers, &shared.config.transports, Role::Reader) else {
            return fail(StatusCode::UnsupportedTransport);
        };
        match &self.chosen {
            Some(chosen) if chosen.line == line => return fail(StatusCode::BadRequest),
            // One line at a time, as Dahua and Amcrest cameras answer a second.
            Some(_) => return fail(StatusCode::NotEnoughBandwidth),
            None => {}
        }
        let Some(format) = self.lines.get(line) else { return fail(StatusCode::NotFound) };
        let Some(channels) = transport::assign_channels(offer.channels, taken) else {
            return fail(StatusCode::BadRequest);
        };
        self.cap = Some(Cap::new(format.clock_rate));
        self.chosen = Some(Chosen { line, payload_type: crate::talk_sdp::payload_type_of(format, line), channels });
        let header = format!("RTP/AVP/TCP;unicast;interleaved={}-{}", channels.0, channels.1);
        reply(request, StatusCode::Ok).header(TRANSPORT, header).header(SESSION, session).build(Vec::new())
    }

    /// `PLAY` was answered: the client's packets are heard from now.
    pub(crate) fn play(&mut self) {
        self.playing = true;
    }

    /// One interleaved packet. RTCP and channels no line uses are ignored.
    pub(crate) fn on_data(&mut self, channel: u8, packet: &[u8], now: Instant) {
        let Some(chosen) = self.chosen.as_ref().filter(|_| self.playing) else { return };
        if channel != chosen.channels.0 {
            return;
        }
        let Ok(rtp) = parse(packet) else {
            self.unreadable += 1;
            return;
        };
        if rtp.payload_type != chosen.payload_type || rtp.payload.is_empty() {
            self.unreadable += u64::from(rtp.payload_type != chosen.payload_type);
            return;
        }
        let pts = self.clock.extend(rtp.timestamp);
        if self.cap.as_mut().is_some_and(|cap| !cap.allows(now, pts)) {
            self.dropped += 1;
            return;
        }
        self.packets += 1;
        let mut frame = TalkFrame::new(pts, rtp.payload.to_vec());
        frame.marker = rtp.marker;
        match &mut self.link {
            Link::Open(handle) => {
                if handle.send(frame).is_err() {
                    self.dropped += 1;
                }
            }
            Link::Opening { pending, .. } => {
                if pending.len() >= MAX_PENDING {
                    pending.pop_front();
                    self.dropped += 1;
                }
                pending.push_back(frame);
            }
            Link::Idle => {
                let Some(input) = self.lines.get(chosen.line).cloned() else { return };
                let (stream, tag) = (self.stream.clone(), self.tag.clone());
                let task = tokio::spawn(async move { stream.open_talk(TalkWant::live(vec![input]), tag).await });
                self.link = Link::Opening { task, pending: VecDeque::from([frame]) };
            }
        }
    }

    /// Resolves with why the connection must end: the line could not be
    /// opened, or it ended (a newer line took the speaker, it hung up, it ran
    /// its time). Never, while the line is open or nothing was sent.
    pub(crate) async fn ended(&mut self) -> &'static str {
        loop {
            match &mut self.link {
                Link::Opening { task, pending } => {
                    let joined = task.await;
                    let waiting = std::mem::take(pending);
                    self.link = Link::Idle;
                    match joined {
                        Ok(Ok(handle)) => {
                            for frame in waiting {
                                if handle.send(frame).is_err() {
                                    self.dropped += 1;
                                }
                            }
                            self.link = Link::Open(Box::new(handle));
                        }
                        Ok(Err(error)) => {
                            tracing::debug!(stream = self.stream.name(), %error, "rtsp: talk could not be opened");
                            return "talk could not be opened";
                        }
                        Err(_) => return "talk task failed",
                    }
                }
                Link::Open(handle) => {
                    let error = handle.ended().await;
                    tracing::debug!(stream = self.stream.name(), %error, "rtsp: talk ended");
                    return "talk ended";
                }
                Link::Idle => std::future::pending().await,
            }
        }
    }
}
