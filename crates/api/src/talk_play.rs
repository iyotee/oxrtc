//! A sound played on a camera's speaker (F12C2): the line it holds, the task
//! that carries the player's PCM into it, and the registry `GET /api/talk`
//! lists and `DELETE /api/talk` stops.
//!
//! The order is deliberate: what the speaker takes is probed first (cached by
//! the core), so the player is asked for the rate the speaker wants; the
//! player is started next, so that a refused or missing input answers before a
//! speaker's session is opened; the line is opened last. Whatever fails after
//! the player started drops it, which kills its FFmpeg.

use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use oxrtc_core::talk::{TalkError, TalkFormat, TalkFrame, TalkKind, TalkWant};
use oxrtc_core::{CancellationToken, Codec, ConsumerTag, Stream, TalkHandle, TalkProbe};
use tracing::{debug, info, warn};

use crate::ApiState;
use crate::playback::{PlaybackError, PlaybackRequest, PlaybackStream};
use crate::routes::{Fail, text};
use crate::talk_source::{Input, Wanted};
use crate::talk_wire::{ADAPTER_RATE, Wire};

/// How long the last frames of a finished sound are given to leave the line
/// before it closes, on top of the line's own queue age (go2rtc waits a second).
const DRAIN_EXTRA: Duration = Duration::from_millis(300);
/// What a refused request is told to wait.
const RETRY_AFTER: u64 = 5;

/// One sound being played on a speaker.
pub(crate) struct Line {
    /// Its number in this process.
    pub(crate) id: u64,
    /// The stream whose speaker plays it.
    pub(crate) dst: String,
    /// `file`, `live`, `stream` or `text`.
    pub(crate) origin: &'static str,
    /// What is played, redacted and cut: never a credential.
    pub(crate) input: String,
    /// The address that asked, when it is known.
    pub(crate) remote: Option<IpAddr>,
    /// When it started.
    pub(crate) started: Instant,
    /// The line itself.
    pub(crate) handle: TalkHandle,
    /// Ends the player and the task.
    cancel: CancellationToken,
    /// Frames of PCM the player handed over.
    pub(crate) pcm_frames: AtomicU64,
    /// Frames the line refused.
    pub(crate) refused: AtomicU64,
}

impl Line {
    /// Ends it now: the speaker gets nothing more and the player is killed.
    pub(crate) fn stop(&self) {
        self.handle.stop();
        self.cancel.cancel();
    }
}

/// The sounds playing, by number.
#[derive(Default)]
pub(crate) struct Plays {
    next: AtomicU64,
    lines: Mutex<Vec<Arc<Line>>>,
}

impl std::fmt::Debug for Plays {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plays").field("lines", &self.len()).finish()
    }
}

impl Plays {
    /// Lines playing now.
    pub(crate) fn len(&self) -> usize {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// The lines playing now, oldest first.
    pub(crate) fn all(&self) -> Vec<Arc<Line>> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Stops every sound playing on `dst`; how many there were.
    pub(crate) fn stop(&self, dst: &str) -> usize {
        let found: Vec<_> = self.all().into_iter().filter(|line| line.dst == dst).collect();
        for line in &found {
            line.stop();
        }
        found.len()
    }

    fn next_id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn add(&self, line: Arc<Line>) {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner).push(line);
    }

    fn remove(&self, id: u64) {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner).retain(|line| line.id != id);
    }
}

/// A status and a text for a player that refused.
pub(crate) fn playback_fail(error: PlaybackError) -> Fail {
    let status = match &error {
        PlaybackError::Invalid(_) => StatusCode::BAD_REQUEST,
        PlaybackError::Forbidden(_) => StatusCode::FORBIDDEN,
        PlaybackError::NotFound(_) => StatusCode::NOT_FOUND,
        PlaybackError::Busy(_) => StatusCode::SERVICE_UNAVAILABLE,
        PlaybackError::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let mut fail = text(status, format!("streams: {error}"));
    if status == StatusCode::SERVICE_UNAVAILABLE {
        fail.retry_after = Some(RETRY_AFTER);
    }
    fail
}

/// A status and a text for a speaker that could not be reached: go2rtc
/// answers `500` for all of it; a bound that was reached is a `503`.
pub(crate) fn talk_fail(dst: &str, error: &TalkError) -> Fail {
    let (status, reason) = match error {
        TalkError::NoSpeaker(_) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{dst}: no speaker")),
        TalkError::NoFormat { speaker, input } => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "codecs not matched: {} => {}",
                input.iter().map(|f| format!("audio:{f}")).collect::<Vec<_>>().join(","),
                speaker.iter().map(|f| format!("audio:{f}")).collect::<Vec<_>>().join(","),
            ),
        ),
        TalkError::Busy(_) | TalkError::Limit(_) => (StatusCode::SERVICE_UNAVAILABLE, error.to_string()),
        TalkError::Unsupported(_) => (StatusCode::NOT_IMPLEMENTED, error.to_string()),
        other => (StatusCode::INTERNAL_SERVER_ERROR, format!("{dst}: {other}")),
    };
    let mut fail = text(status, format!("streams: {reason}"));
    if status == StatusCode::SERVICE_UNAVAILABLE {
        fail.retry_after = Some(RETRY_AFTER);
    }
    fail
}

/// What a request asks of the speakers of a stream, from what they take.
struct Choice {
    inputs: Vec<TalkFormat>,
    source: Option<usize>,
    rate: u32,
}

/// The first speaker, in the stream's order, that takes a codec encoded here:
/// its own format is the input, so the line needs no converter. Failing that,
/// L16 at 16 kHz for the converter the hub has (`has_adapter`).
fn choose(probes: &[TalkProbe], has_adapter: bool) -> Result<Choice, TalkError> {
    for probe in probes {
        let Ok(formats) = &probe.formats else { continue };
        if let Some(format) = formats.iter().find(|f| Wire::of(f).is_some()) {
            return Ok(Choice { inputs: vec![format.clone()], source: Some(probe.index), rate: format.clock_rate });
        }
    }
    let heard: Vec<String> =
        probes.iter().filter_map(|p| p.formats.as_ref().ok()).flatten().map(TalkFormat::name).collect();
    if has_adapter && !heard.is_empty() {
        let input = TalkFormat::new(Codec::L16, ADAPTER_RATE, 1);
        return Ok(Choice { inputs: vec![input], source: None, rate: ADAPTER_RATE });
    }
    if !heard.is_empty() {
        let offered = [Codec::Pcma, Codec::Pcmu, Codec::L16].map(|c| TalkFormat::new(c, 8000, 1).name());
        return Err(TalkError::NoFormat { speaker: heard, input: offered.to_vec() });
    }
    let errors: Vec<&TalkError> = probes.iter().filter_map(|p| p.formats.as_ref().err()).collect();
    Err(errors
        .iter()
        .find(|e| !matches!(e, TalkError::NoSpeaker(_)))
        .or(errors.first())
        .map_or_else(|| TalkError::NoSpeaker("no source has a speaker".to_owned()), |e| (*e).clone()))
}

/// This server's own RTSP address of `name`, which a stream played on another
/// is read through (FFmpeg reads it as a camera; the route knows `name`).
fn own_address(state: &ApiState, name: &str) -> Result<String, Fail> {
    let port = crate::streams::own_rtsp_port(state).ok_or_else(|| {
        text(
            StatusCode::INTERNAL_SERVER_ERROR,
            "streams: a stream of this server is played through its RTSP server, which is off",
        )
    })?;
    Ok(format!("rtsp://127.0.0.1:{port}/{name}"))
}

/// The label of an input in a listing: a URL with no user information, cut.
fn label(input: &str) -> String {
    let redacted = oxrtc_core::spec::redact(input);
    redacted.chars().take(200).collect()
}

/// Starts `wanted` on the speaker of stream `dst`. On `Ok` the sound plays in
/// a task of its own and the line is in the registry until it ends.
pub(crate) async fn start(
    state: &ApiState,
    stream: &Arc<Stream>,
    wanted: Wanted,
    peer: Option<IpAddr>,
) -> Result<Arc<Line>, Fail> {
    let dst = stream.name().to_owned();
    let Some(player) = state.playback() else {
        return Err(text(StatusCode::NOT_IMPLEMENTED, "streams: no audio player in this build"));
    };
    let hub = state.hub.clone();
    let limits = hub.limits().talk.clone();
    let mut speech = None;
    let (address, own) = match &wanted.input {
        Input::Address(address) => (address.clone(), false),
        Input::Name(name) => {
            if name == &dst {
                return Err(text(StatusCode::BAD_REQUEST, "streams: a stream cannot play into itself"));
            }
            (own_address(state, name)?, true)
        }
        Input::Speech(request) => {
            speech = Some(request.clone());
            (String::new(), false)
        }
    };
    let cancel = CancellationToken::new();
    let probes = stream.talk_formats(cancel.child_token()).await;
    let choice = choose(&probes, hub.talk_adapter().is_some()).map_err(|e| talk_fail(&dst, &e))?;
    let max = wanted.duration.map_or(limits.max_duration_play, |d| d.min(limits.max_duration_play));
    let request = PlaybackRequest {
        input: address.clone(),
        speech: speech.clone(),
        pacing: wanted.pacing,
        rate: choice.rate,
        volume: wanted.volume,
        looped: wanted.looped,
        max_duration: max,
        own,
    };
    let sound = player.play(request, cancel.child_token()).await.map_err(playback_fail)?;
    let want = TalkWant { inputs: choice.inputs, kind: TalkKind::Playback, takeover: None, source: choice.source };
    let mut tag = ConsumerTag::new("api");
    if let Some(peer) = peer {
        tag = tag.with_remote(peer.to_string());
    }
    let handle = stream.open_talk(want, tag).await.map_err(|e| talk_fail(&dst, &e))?;
    let Some(wire) = Wire::of(handle.input_format()) else {
        handle.stop();
        return Err(text(
            StatusCode::INTERNAL_SERVER_ERROR,
            "streams: the line's format is not one a sound is made in",
        ));
    };
    let rate = handle.input_format().clock_rate;
    let id = state.plays.next_id();
    let what = match &speech {
        Some(request) => request.text.clone(),
        None if own => format!("stream:{}", address.rsplit('/').next().unwrap_or_default()),
        None => address,
    };
    let line = Arc::new(Line {
        id,
        dst: dst.clone(),
        origin: wanted.origin.as_str(),
        input: label(&what),
        remote: peer,
        started: Instant::now(),
        handle,
        cancel,
        pcm_frames: AtomicU64::new(0),
        refused: AtomicU64::new(0),
    });
    state.plays.add(line.clone());
    info!(stream = %dst, origin = line.origin, speaker = line.handle.source(), format = %line.handle.speaker_format(), "talk: playing on a speaker");
    let drain = limits.queue.max_age + DRAIN_EXTRA;
    let plays = state.plays.clone();
    tokio::spawn(carry(line.clone(), sound, wire, rate, drain, plays));
    Ok(line)
}

/// Carries the player's frames into the line until either ends.
async fn carry(
    line: Arc<Line>,
    mut sound: Box<dyn PlaybackStream>,
    wire: Wire,
    rate: u32,
    drain: Duration,
    plays: Arc<Plays>,
) {
    let mut finished = false;
    loop {
        tokio::select! {
            biased;
            () = line.cancel.cancelled() => break,
            _ = line.handle.ended() => break,
            item = sound.next() => match item {
                None => { finished = true; break }
                Some(Err(error)) => { warn!(stream = %line.dst, %error, "talk: the sound stopped"); break }
                Some(Ok(frame)) => {
                    line.pcm_frames.fetch_add(1, Ordering::Relaxed);
                    let micros = u128::from(u64::try_from(frame.offset.as_micros()).unwrap_or(u64::MAX));
                    let pts = i64::try_from(micros * u128::from(rate) / 1_000_000).unwrap_or(i64::MAX);
                    let payload = wire.encode(&frame.pcm);
                    if payload.is_empty() {
                        continue;
                    }
                    if let Err(error) = line.handle.send(TalkFrame::new(pts, payload)) {
                        debug!(stream = %line.dst, %error, "talk: a frame was refused");
                        line.refused.fetch_add(1, Ordering::Relaxed);
                        if matches!(error, oxrtc_core::talk::TalkSendError::Ended(_)) {
                            break;
                        }
                    }
                }
            },
        }
    }
    drop(sound);
    if finished {
        // The sound ended on its own: what is queued is let go to the speaker.
        tokio::select! {
            () = tokio::time::sleep(drain) => {}
            () = line.cancel.cancelled() => {}
            _ = line.handle.ended() => {}
        }
    }
    line.stop();
    plays.remove(line.id);
    debug!(stream = %line.dst, id = line.id, "talk: the sound ended");
}
