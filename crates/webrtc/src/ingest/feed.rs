//! What a publisher's `Rtc` gives the session, and what the session asks of
//! it: the reassembled units to the stream's tracks, the requests for a
//! picture, the counters the listing reads.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Instant;

use oxrtc_core::MediaKind;
use str0m::media::{KeyframeRequestKind, MediaData, MediaKind as RtcKind, Mid};
use str0m::net::Transmit;
use str0m::{Event, IceConnectionState, Input, Output, Rtc, RtcError};
use tracing::debug;

use super::rate::{Rate, Verdict};
use super::stats::{Publication, Refresh, TrackStats};
use crate::client::codecs::track_codec;
use crate::client::frames::{Incoming, MAX_LINES, Publisher};
use crate::client::keyframe::Keyframes;
use crate::client::stats::Reception;
use crate::client::timing::Report;

/// What the session counted of one line, beside str0m's own statistics.
struct Line {
    mid: Mid,
    stats: TrackStats,
}

pub(crate) struct State {
    pub(crate) connected: Option<Instant>,
    /// When each picture not started is asked for next, shared with the pulled source (D176).
    pub(crate) keyframes: Keyframes,
    last_seq: HashMap<Mid, u64>,
    /// In the order their first unit came.
    lines: Vec<Line>,
    reception: Reception,
    /// The pictures published and when they were counted, for the frame rate.
    pictures: (Instant, u64),
    fps: u32,
}

impl State {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            connected: None,
            keyframes: Keyframes::default(),
            last_seq: HashMap::new(),
            lines: Vec::new(),
            reception: Reception::default(),
            pictures: (now, 0),
            fps: 0,
        }
    }
}

/// What a step needs besides the `Rtc` and the state.
pub(crate) struct Feed<'a> {
    pub(crate) publisher: &'a mut Publisher,
    pub(crate) publication: &'a Publication,
    pub(crate) videos: &'a [Mid],
    pub(crate) rate: &'a mut Rate,
}

/// Advances the `Rtc` to now, hands it what the peer sent to the publisher
/// end, and collects what it has to send. Returns when it next needs the
/// clock, or why the session is over.
pub(crate) fn drive(
    rtc: &mut Rtc,
    state: &mut State,
    feed: &mut Feed<'_>,
    transmits: &mut Vec<Transmit>,
) -> Result<Instant, String> {
    let now = Instant::now();
    rtc.handle_input(Input::Timeout(now)).map_err(|e| e.to_string())?;
    loop {
        let output = match rtc.poll_output() {
            Ok(output) => output,
            // A unit str0m could not put together (a NAL type it does not read,
            // a broken fragment) is that unit lost and no more: str0m has
            // dropped it and goes on, as go2rtc and MediaMTX go on past a bad
            // packet. Its picture is asked for again.
            Err(RtcError::Packet(mid, _, error)) => {
                debug!(%error, "a unit from the publisher could not be read");
                if feed.videos.contains(&mid) {
                    feed.publisher.lost(mid);
                    state.keyframes.want(mid, now);
                }
                continue;
            }
            Err(error) => return Err(error.to_string()),
        };
        match output {
            Output::Timeout(at) => {
                if state.keyframes.next_due().is_some_and(|due| now >= due) {
                    ask_for_pictures(rtc, state, feed, now);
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
                    feed.publication.connected();
                    want_pictures(rtc, state, feed, now, false);
                }
                // Lost, once it was there. Before that str0m says the same of
                // a peer it has not heard yet (about 15 s): the handshake's own
                // deadline ends that one, which the file sets.
                Event::IceConnectionStateChange(IceConnectionState::Disconnected) if state.connected.is_some() => {
                    return Err("ice disconnected".into());
                }
                Event::Closed => return Err("closed by the peer".into()),
                Event::MediaData(data) => media(&data, state, feed, now)?,
                Event::MediaIngressStats(stats) => {
                    state.reception.ingress(&stats, &feed.publication.shared);
                    if let (Some(line), Some((nack, rtt_ms, jitter_ms))) =
                        (state.lines.iter_mut().find(|l| l.mid == stats.mid), state.reception.counts(stats.mid))
                    {
                        line.stats.nack = nack;
                        line.stats.rtt_ms = rtt_ms;
                        line.stats.jitter_ms = jitter_ms;
                    }
                    let bytes = feed.publication.shared.bytes.load(Ordering::Relaxed);
                    state.reception.bitrate(now, bytes, &feed.publication.shared);
                    refresh(state, feed, now);
                }
                _ => {}
            },
        }
    }
}

/// One reassembled unit from the peer, to the stream's tracks.
fn media(data: &MediaData, state: &mut State, feed: &mut Feed<'_>, now: Instant) -> Result<(), String> {
    let spec = data.params.spec();
    let shared = &feed.publication.shared;
    let (first, last) = (**data.seq_range.start(), **data.seq_range.end());
    let missing = match state.last_seq.insert(data.mid, last) {
        Some(before) if first > before.saturating_add(1) && first - before < 1 << 15 => first - before - 1,
        _ => 0,
    };
    let packets = last.saturating_sub(first).saturating_add(1);
    shared.packets.fetch_add(packets, Ordering::Relaxed);
    shared.lost.fetch_add(missing, Ordering::Relaxed);
    state.reception.clock(data.mid, spec.clock_rate.get());
    if let Some((codec, kind)) = track_codec(spec.codec) {
        let at = state.lines.iter().position(|l| l.mid == data.mid).or_else(|| {
            (state.lines.len() < MAX_LINES).then(|| {
                state.lines.push(Line {
                    mid: data.mid,
                    stats: TrackStats {
                        mid: data.mid.to_string(),
                        kind,
                        codec,
                        packets: 0,
                        bytes: 0,
                        lost: 0,
                        jitter_ms: 0,
                        rtt_ms: 0,
                        nack: 0,
                    },
                });
                state.lines.len() - 1
            })
        });
        if let Some(line) = at.and_then(|at| state.lines.get_mut(at)) {
            line.stats.packets = line.stats.packets.saturating_add(packets);
            line.stats.lost = line.stats.lost.saturating_add(missing);
        }
    }
    match feed.rate.take(now, data.data.len()) {
        Verdict::Taken => {}
        // What is over the rate is not published; a picture that lost a unit
        // needs its next keyframe, which the publisher's gate asks for.
        Verdict::Dropped => {
            if spec.codec.is_video() {
                feed.publisher.lost(data.mid);
                state.keyframes.want(data.mid, now);
            }
            return Ok(());
        }
        Verdict::Cut => return Err("the publisher stayed over webrtc.publish_max_mbps".into()),
    }
    let size = data.data.len() as u64;
    shared.bytes.fetch_add(size, Ordering::Relaxed);
    if let Some(line) = state.lines.iter_mut().find(|l| l.mid == data.mid) {
        line.stats.bytes = line.stats.bytes.saturating_add(size);
    }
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
    if feed.publisher.push(&unit, now).keyframe_wanted && video {
        state.keyframes.want(data.mid, now);
    } else if video && !feed.publisher.video_waiting(data.mid) {
        state.keyframes.done(data.mid);
    }
    Ok(())
}

/// What the listing reads, once a second (str0m's statistics event) and when
/// the session connects: the picture's size and rate, the lines, the counts.
pub(crate) fn refresh(state: &mut State, feed: &Feed<'_>, now: Instant) {
    let published = feed.publisher.stats();
    let since = now.saturating_duration_since(state.pictures.0);
    if state.pictures.1 == 0 {
        // The window opens with the first picture, not with the connection: a camera
        // that starts late has not run at a low rate.
        state.pictures = (now, published.pictures);
    } else if since >= crate::client::stats::INTERVAL {
        let pictures = published.pictures.saturating_sub(state.pictures.1);
        let millis = u64::try_from(since.as_millis()).unwrap_or(u64::MAX).max(1);
        state.fps = u32::try_from((pictures * 1000 + millis / 2) / millis).unwrap_or(u32::MAX);
        state.pictures = (now, published.pictures);
    }
    let listed = feed.publisher.listed();
    let size =
        listed.iter().find(|track| track.kind == MediaKind::Video).and_then(oxrtc_mp4::picture_size).unwrap_or((0, 0));
    let tracks: Vec<TrackStats> = state.lines.iter().map(|line| line.stats.clone()).collect();
    feed.publication.refresh(Refresh {
        keyframes: published.keyframes,
        dropped: published.dropped.saturating_add(feed.rate.dropped),
        announced: !listed.is_empty(),
        size,
        fps: state.fps,
        reports: (published.aligned, published.unbelieved),
        codecs: listed.iter().map(|track| track.codec).collect(),
        tracks,
    });
}

/// A picture is wanted on every video line: the session connected, or a
/// reader asked (`hurry` puts the request ahead of the schedule, within the
/// rate bound of [`crate::client::keyframe`]).
pub(crate) fn want_pictures(rtc: &mut Rtc, state: &mut State, feed: &Feed<'_>, now: Instant, hurry: bool) {
    for mid in feed.videos {
        if rtc.media(*mid).is_none_or(|m| m.kind() != RtcKind::Video) {
            continue;
        }
        if hurry {
            state.keyframes.hurry(*mid, now);
        } else {
            state.keyframes.want(*mid, now);
        }
    }
    ask_for_pictures(rtc, state, feed, now);
}

/// Sends the requests that are due: a PLI, or a FIR where the answer
/// negotiated one and the schedule says so (the pulled source's schedule).
fn ask_for_pictures(rtc: &mut Rtc, state: &mut State, feed: &Feed<'_>, now: Instant) {
    let shared = &feed.publication.shared;
    for mid in feed.videos {
        let Some(mut writer) = rtc.writer(*mid) else { continue };
        let fir = writer.is_request_keyframe_possible(KeyframeRequestKind::Fir);
        let Some(kind) = state.keyframes.take(*mid, now, fir) else { continue };
        match writer.request_keyframe(None, kind) {
            Ok(()) => match kind {
                KeyframeRequestKind::Pli => shared.pli_sent.fetch_add(1, Ordering::Relaxed),
                KeyframeRequestKind::Fir => shared.fir_sent.fetch_add(1, Ordering::Relaxed),
            },
            // The peer's stream is known from its first packet: until then
            // there is no SSRC to ask about.
            Err(RtcError::NoReceiverSource(_)) => {
                state.keyframes.unsent(*mid, now);
                continue;
            }
            // Not negotiated for this line: the line is not asked again.
            Err(_) => {
                state.keyframes.done(*mid);
                continue;
            }
        };
    }
}
