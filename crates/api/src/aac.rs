//! `GET /api/stream.aac` (F14, TSOUT1), go2rtc's: the stream's AAC as one
//! endless ADTS file over HTTP (`audio/aac`, chunked), for an `<audio src>`
//! (Chrome and Safari play ADTS), VLC, ffplay, FFmpeg, a radio-style player.
//!
//! Each access unit of the stream's AAC track is written behind its ADTS
//! header ([`oxrtc_core::aac::Adts`], the one the MPEG-TS writer uses), as
//! the subscription gives it: no decode, no re-encode, no buffer of the
//! response's own ([`crate::rawout`]). A reader slower than the stream loses
//! frames in its subscription's queue and plays on: every ADTS frame stands
//! alone.
//!
//! The query: `src`; `duration` (seconds of media, as `stream.mp4`),
//! `filename` (`Content-Disposition`), and oxrtc's `start` and `queue`.
//! go2rtc 1.9.15 reads no other (its `audio` and `video` are ignored here
//! too: the route is the AAC track or nothing).
//!
//! A stream with no AAC track answers `404` with what it carries instead
//! (go2rtc answers `500`, "codecs not matched"): G.711 and Opus are not
//! turned into AAC here (D76: FFmpeg's `#audio=aac` on the source makes a
//! stream that has one, and it is then this route's).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use bytes::{Bytes, BytesMut};
use oxrtc_core::aac::{Adts, AudioConfig};
use oxrtc_core::video_fallback::{self, Untaken};
use oxrtc_core::{Codec, CodecParams, Event, Refusals, Stream, SubEnd, SubscribeError, Subscription, TrackInfo, Want};

use crate::ApiState;
use crate::fmp4::LOSS_REPORT_EVERY;
use crate::rawout::{self, Next, Piece, Producer, RawBody};
use crate::routes::{Fail, Query, Reply, text};

/// go2rtc's name for these consumers, which `/api/streams` lists.
pub const CONSUMER_KIND: &str = "aac";

/// The `Content-Type` of `stream.aac`, go2rtc's.
pub const CONTENT_TYPE: &str = "audio/aac";

/// How long what a stream carries is waited for when it has no AAC, to name
/// it in the answer.
const LISTING_WAIT: Duration = Duration::from_secs(2);

/// The wish of `stream.aac`: the AAC track alone.
pub fn wish() -> Want {
    rawout::sound_only(&[Codec::Aac])
}

/// The AAC track of `tracks`, its index and its ADTS header, or why there
/// is none to write.
fn track_of(tracks: &[TrackInfo]) -> Result<(usize, Adts, u32), String> {
    let (at, track) = tracks
        .iter()
        .enumerate()
        .find(|(_, t)| t.codec == Codec::Aac)
        .ok_or_else(|| "the stream has no AAC track".to_owned())?;
    let CodecParams::Aac { config } = &track.params else {
        return Err("the stream's AAC track has no AudioSpecificConfig".to_owned());
    };
    let config = AudioConfig::parse(config).map_err(|e| format!("the stream's AAC config is unreadable: {e}"))?;
    let adts = Adts::of(&config).map_err(|e| format!("the stream's AAC cannot be written as ADTS: {e}"))?;
    Ok((at, adts, track.clock_rate.max(1)))
}

/// What a stream carries, in words, for the answer of one that has no AAC.
async fn carries(stream: &Arc<Stream>, tag: oxrtc_core::ConsumerTag) -> Option<String> {
    let everything = Want::all();
    let listing = video_fallback::with_tracks(stream, &everything, tag);
    let (subscription, tracks) = tokio::time::timeout(LISTING_WAIT, listing).await.ok()?.ok()?;
    drop(subscription);
    let names: Vec<&str> = tracks.iter().map(|t| t.codec.as_str()).collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// `GET /api/stream.aac`: answered once the track list is there, so that a
/// stream with no AAC is an answer, not an empty body.
pub(crate) async fn stream_aac(State(state): State<ApiState>, request: Request) -> Reply {
    let query = Query::of(request.uri())?;
    let asked = rawout::asked(&state, &request, &query, false, CONSUMER_KIND)?;
    let (until, _ignored) = crate::mp4::duration(query.first("duration"));
    let slot = rawout::slot(&state, asked.remote, "aac response")?;
    let name = asked.stream.name().to_owned();
    let wanted = wish();
    let made = tokio::select! {
        () = asked.shutdown.cancelled() => return Err(failed(&name, "the server is stopping")),
        made = video_fallback::with_tracks(&asked.stream, &wanted, asked.tag.clone()) => made,
    };
    let (subscription, tracks) = match made {
        Ok(taken) => taken,
        Err(Untaken::Subscribe(SubscribeError::NoMatchingSource) | Untaken::Ended(SubEnd::NoTracks)) => {
            return Err(no_aac(&name, carries(&asked.stream, asked.tag.clone()).await));
        }
        Err(other) => return Err(failed(&name, &other.to_string())),
    };
    let (track, adts, clock) = track_of(&tracks).map_err(|reason| failed(&name, &reason))?;
    tracing::debug!(stream = %name, "api: stream.aac started");
    let producer = Adtses {
        subscription,
        track,
        framer: Framer { adts, clock, zero: None },
        stream: name,
        remote: asked.tag.remote.clone().unwrap_or_else(|| "-".to_owned()),
        losses: Refusals::every(LOSS_REPORT_EVERY),
    };
    let body = RawBody::new(producer, &state, &asked, "stream.aac", slot, until);
    Ok(body.response(CONTENT_TYPE, asked.filename))
}

fn failed(name: &str, reason: &str) -> Fail {
    rawout::failed(name, "stream.aac", StatusCode::INTERNAL_SERVER_ERROR, reason)
}

/// `404`: the stream exists and has no AAC to give; `carries` says what it
/// has (G.711, Opus), when it could be told.
fn no_aac(name: &str, carries: Option<String>) -> Fail {
    let reason = match carries {
        Some(carries) => format!("the stream has no AAC track (it carries {carries}); stream.aac writes AAC as it is"),
        None => "the stream has no AAC track".to_owned(),
    };
    let fail = text(StatusCode::NOT_FOUND, reason);
    tracing::warn!(stream = %name, "api: stream.aac refused: {}", fail.message());
    fail
}

/// The frames of the AAC track, each behind its ADTS header.
struct Adtses {
    subscription: Subscription,
    /// The AAC track in the subscription's latest list.
    track: usize,
    framer: Framer,
    stream: String,
    remote: String,
    losses: Refusals,
}

/// A frame's bytes and time as the response writes them.
struct Framer {
    adts: Adts,
    /// The track's clock, for `duration`.
    clock: u32,
    /// The first frame's time: the response's zero.
    zero: Option<i64>,
}

impl Framer {
    /// A new track list: the AAC track again, its header too (a source
    /// that comes back with another rate is still one ADTS stream), and
    /// its index; or why the response ends, when there is none.
    fn retracked(&mut self, tracks: &[TrackInfo]) -> Result<usize, String> {
        let (track, adts, clock) = track_of(tracks)?;
        if clock != self.clock {
            self.zero = None;
        }
        (self.adts, self.clock) = (adts, clock);
        Ok(track)
    }

    /// The frame as ADTS, with the media time it begins at; `None` for a
    /// unit ADTS cannot carry (empty, or past what its length counts).
    fn piece(&mut self, pts: i64, unit: &[u8]) -> Option<Piece> {
        let header = self.adts.header(unit.len())?;
        let zero = *self.zero.get_or_insert(pts);
        let ticks = u64::try_from(pts.saturating_sub(zero)).unwrap_or(0);
        let nanos = u128::from(ticks) * 1_000_000_000 / u128::from(self.clock);
        let at = Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX));
        let mut out = BytesMut::with_capacity(Adts::LEN + unit.len());
        out.extend_from_slice(&header);
        out.extend_from_slice(unit);
        Some(Piece { bytes: Bytes::from(out), at })
    }
}

impl Producer for Adtses {
    async fn next(&mut self) -> Next {
        loop {
            match self.subscription.recv().await {
                Ok(Event::Tracks(tracks)) => match self.framer.retracked(&tracks) {
                    Ok(track) => self.track = track,
                    Err(reason) => return Next::End(reason),
                },
                Ok(Event::Frame { track, frame }) if track == self.track => {
                    // An empty unit or one past what a header counts is
                    // none that ADTS can carry: skipped, the next is read.
                    if let Some(piece) = self.framer.piece(frame.pts, &frame.data) {
                        return Next::Pieces(vec![piece]);
                    }
                }
                Ok(Event::Frame { .. }) => {}
                Ok(Event::Discontinuity) => {
                    if let Some(losses) = self.losses.refused() {
                        tracing::info!(
                            stream = %self.stream,
                            remote = %self.remote,
                            losses,
                            "api: aac reader fell behind the stream: frames dropped"
                        );
                    }
                }
                Err(end) => return Next::End(format!("streams: {end}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aac(config: &'static [u8]) -> TrackInfo {
        TrackInfo::audio(Codec::Aac, 48_000, 2).with_params(CodecParams::Aac { config: Bytes::from_static(config) })
    }

    #[test]
    fn the_aac_track_is_found_among_others() {
        let tracks = [TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Pcma, 8000, 1), aac(&[0x11, 0x90])];
        let (at, adts, clock) = track_of(&tracks).unwrap();
        assert_eq!((at, clock), (2, 48_000));
        assert_eq!(adts.header(100), Some([0xFF, 0xF1, 0x4C, 0x80, 0x0D, 0x7F, 0xFC]));
    }

    #[test]
    fn a_stream_without_usable_aac_says_why() {
        let g711 = [TrackInfo::audio(Codec::Pcma, 8000, 1)];
        assert!(track_of(&g711).unwrap_err().contains("no AAC track"));
        let bare = [TrackInfo::audio(Codec::Aac, 48_000, 2)];
        assert!(track_of(&bare).unwrap_err().contains("AudioSpecificConfig"));
        // An explicit 48 kHz rate: no index for ADTS to name.
        let explicit = [aac(&[0x17, 0x80, 0x5d, 0xc0, 0x10])];
        assert!(track_of(&explicit).unwrap_err().contains("ADTS"));
        assert!(track_of(&[aac(&[0x11])]).unwrap_err().contains("unreadable"));
    }

    #[test]
    fn a_new_track_list_keeps_the_header_current_or_ends_the_response() {
        let (_, adts, clock) = track_of(&[aac(&[0x11, 0x90])]).unwrap();
        let mut framer = Framer { adts, clock, zero: Some(7) };
        // The same rate, the track one place later: the zero is kept.
        let list = [TrackInfo::video(Codec::H264), aac(&[0x11, 0x90])];
        assert_eq!(framer.retracked(&list), Ok(1));
        assert_eq!(framer.zero, Some(7));
        // Another config: the header follows it.
        let mono = [aac(&[0x11, 0x88])];
        assert_eq!(framer.retracked(&mono), Ok(0));
        assert_eq!(framer.piece(7, &[1]).map(|p| p.bytes[3] >> 6), Some(1), "one channel now");
        // Another clock starts the media time again.
        let wide = [TrackInfo::audio(Codec::Aac, 44_100, 2)
            .with_params(CodecParams::Aac { config: Bytes::from_static(&[0x12, 0x10]) })];
        assert_eq!(framer.retracked(&wide), Ok(0));
        assert_eq!(framer.zero, None);
        // No AAC left: it ends.
        assert!(framer.retracked(&[TrackInfo::audio(Codec::Opus, 48_000, 2)]).is_err());
    }

    #[test]
    fn media_time_runs_from_the_first_frame() {
        let (_, adts, clock) = track_of(&[aac(&[0x11, 0x90])]).unwrap();
        let mut body = Framer { adts, clock, zero: None };
        let first = body.piece(10_000, &[1, 2, 3]).unwrap();
        let second = body.piece(10_000 + 48_000, &[4]).unwrap();
        assert_eq!((first.at, second.at), (Duration::ZERO, Duration::from_secs(1)));
        assert_eq!(first.bytes.len(), Adts::LEN + 3);
        assert!(body.piece(0, &[]).is_none(), "an empty unit is not a frame");
        assert!(body.piece(0, &vec![0; Adts::MAX_PAYLOAD + 1]).is_none());
        // Before the zero (a reordered frame) counts as the zero.
        assert_eq!(body.piece(5, &[1]).unwrap().at, Duration::ZERO);
    }
}
