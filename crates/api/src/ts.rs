//! `GET /api/stream.ts` (F14, TSOUT2), go2rtc's: the stream as one endless
//! MPEG-TS over HTTP (`video/mp2t`, chunked), for ffplay, VLC, FFmpeg, a
//! set-top box, `mpegts.js` in a browser.
//!
//! The frames come from the subscription as for `stream.mp4`
//! ([`crate::fmp4::FeedOf`] over the MPEG-TS container [`Ts`], so the same
//! track choice, the same zero at the first picture, the cached group of
//! pictures at once and the subscription's queue as the reader's): a reader
//! slower than the stream loses frames, resumes at the video's next keyframe
//! and the consumer's `dropped` says so. The response holds no buffer of
//! its own ([`crate::rawout`]).
//!
//! What the bytes are: the PAT and the PMT first, then each frame as one PES
//! behind its packets, the program clock reference on every picture
//! ([`oxrtc_mpegts::Writer`]), and the two tables again before every
//! keyframe and at least every [`TABLES_EVERY`] of media, so that a reader
//! that joins anywhere has them within 100 ms and syncs at the next
//! keyframe. go2rtc 1.9.15 writes the tables once, at the start, and no PCR
//! (measured: D77).
//!
//! The query: `src`; go2rtc's `video` and `audio` filters among H.264,
//! H.265, AAC and Opus (the default is go2rtc's: H.264 or H.265 and AAC);
//! `duration` and `filename` as `stream.mp4`; and oxrtc's `start` and
//! `queue`. A stream with nothing the writer takes answers `500` with go2rtc's
//! words, `codecs not matched`.

use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use oxrtc_core::{CancellationToken, Codec, Want};
use oxrtc_mp4::HevcEntry;

use crate::ApiState;
use crate::fmp4::container::Ts;
use crate::fmp4::muxer::Out;
use crate::fmp4::{FeedOf, Step, Wish};
use crate::rawout::{self, Next, Piece, Producer, RawBody};
use crate::routes::{Fail, Query, Reply, text};
use crate::unread::Route;

/// go2rtc's name for these consumers, which `/api/streams` lists.
pub const CONSUMER_KIND: &str = "ts";

/// The `Content-Type` of `stream.ts`, go2rtc's: no `codecs` parameter, a TS
/// player reads the tables.
pub const CONTENT_TYPE: &str = "video/mp2t";

/// The most media between two copies of the tables, whatever the keyframes.
pub const TABLES_EVERY: Duration = Duration::from_millis(100);

type TsFeed = FeedOf<Ts>;

/// Every codec the writer takes, in the order every egress shares.
fn writable() -> Want {
    Want::preferred(&[Codec::H264, Codec::H265, Codec::Aac, Codec::Opus])
}

/// What a `stream.ts` query asks for: go2rtc's `video` and `audio` filters,
/// narrowed to what the writer takes, and its default (H.264 or H.265 and
/// AAC) when it names neither. The sources are then chosen in the order
/// every egress shares: a camera's own H.265 before an H.264 transcode, the
/// transcode when `video=h264` asks for it.
pub fn stream_wish(query: &str) -> Result<Wish, String> {
    let want = rawout::filtered(query, &writable(), &Want::preferred(&[Codec::H264, Codec::H265, Codec::Aac]))?;
    Ok(Wish { want, hevc: HevcEntry::Hvc1, receivers: None })
}

fn failed(name: &str, reason: &str) -> Fail {
    rawout::failed(name, "stream.ts", StatusCode::INTERNAL_SERVER_ERROR, reason)
}

/// When the tables are written again: at the start, with every new track
/// list, before each picture a decoder can begin at, and after
/// [`TABLES_EVERY`] of media without them.
struct Tables {
    /// The media time of the latest copy; `None` when one is due now.
    last: Option<Duration>,
}

impl Tables {
    const fn new() -> Self {
        Self { last: None }
    }

    /// Whether the tables go before a frame at `at`: one that is due now
    /// goes first, then a keyframe, then the first frame of the leading
    /// track (the video's; any frame of a stream with no picture) after
    /// [`TABLES_EVERY`]. A sound frame never counts the time: its clock is
    /// not the picture's, and mixed in it would hold the tables back.
    fn due(&self, at: Duration, keyframe: bool, lead: bool) -> bool {
        match self.last {
            None => true,
            Some(last) => keyframe || (lead && at.saturating_sub(last) >= TABLES_EVERY),
        }
    }
}

/// A feed's frames as MPEG-TS packets, tables included.
struct Packets {
    feed: TsFeed,
    tables: Tables,
}

impl Packets {
    /// The pieces one step of the feed makes; none for a step that only
    /// announces tracks.
    async fn step(&mut self) -> Result<Vec<Piece>, String> {
        let out = match self.feed.next().await {
            Step::Failed(reason) => return Err(reason),
            Step::Send(out) => out,
        };
        let mut pieces = Vec::with_capacity(out.len() + 1);
        for item in out {
            match item {
                // A TS has no MIME type to hold to, and a new track list
                // is a new PMT, not the end of the response.
                Out::Mime(_) => self.feed.untell(),
                Out::Init(_) => self.tables.last = None,
                Out::Binary(bytes) => {
                    let at = self.feed.latest();
                    let muxer = self.feed.muxer();
                    let (keyframe, lead) = (muxer.last_key && muxer.has_video(), muxer.last_lead);
                    if self.tables.due(at, keyframe, lead)
                        && let Some(tables) = self.feed.muxer().tables()
                    {
                        pieces.push(Piece { bytes: tables, at });
                        self.tables.last = Some(at);
                    }
                    pieces.push(Piece { bytes, at });
                }
            }
        }
        Ok(pieces)
    }

    /// The first pieces: until there are some, or why there will be none.
    async fn first(&mut self, shutdown: &CancellationToken) -> Result<Vec<Piece>, String> {
        let waiting = async {
            loop {
                let pieces = self.step().await?;
                if !pieces.is_empty() {
                    return Ok(pieces);
                }
            }
        };
        tokio::select! {
            () = shutdown.cancelled() => Err("the server is stopping".to_owned()),
            made = waiting => made,
        }
    }
}

impl Producer for Packets {
    async fn next(&mut self) -> Next {
        loop {
            match self.step().await {
                Ok(pieces) if pieces.is_empty() => {}
                Ok(pieces) => return Next::Pieces(pieces),
                Err(reason) => return Next::End(reason),
            }
        }
    }
}

/// `GET /api/stream.ts`: answered once the first picture's packets are
/// there, so that a stream with no usable track is an answer, not an empty
/// body.
pub(crate) async fn stream_ts(State(state): State<ApiState>, request: Request) -> Reply {
    let query = Query::of(request.uri())?;
    let raw = request.uri().query().unwrap_or_default();
    let asked = rawout::asked(&state, &request, &query, false, CONSUMER_KIND)?;
    let wish = stream_wish(raw).map_err(|e| text(StatusCode::BAD_REQUEST, e))?;
    let (until, ignored) = crate::mp4::duration(query.first("duration"));
    let slot = rawout::slot(&state, asked.remote, "ts response")?;
    let name = asked.stream.name().to_owned();
    state.unread.report(Route::StreamTs, &name, &ignored.into_iter().collect::<Vec<_>>());
    let feed = TsFeed::start(asked.stream.clone(), wish, asked.tag.clone(), "ts");
    let mut packets = Packets { feed, tables: Tables::new() };
    let first = packets.first(&asked.shutdown).await.map_err(|reason| failed(&name, &reason))?;
    tracing::debug!(stream = %name, "api: stream.ts started");
    let mut body = RawBody::new(packets, &state, &asked, "stream.ts", slot, until);
    for piece in first {
        // The first picture is at zero, before any `duration`.
        body.piece(piece);
    }
    let mut response = body.response(CONTENT_TYPE, asked.filename);
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxrtc_core::MediaWant;

    #[test]
    fn the_default_is_go2rtcs_and_the_filters_are_narrowed_to_the_writer() {
        let default = stream_wish("src=cam").unwrap().want;
        assert_eq!(default, Want::preferred(&[Codec::H264, Codec::H265, Codec::Aac]));
        let opus = stream_wish("src=cam&audio=opus").unwrap().want;
        assert_eq!(opus.audio, MediaWant::OneOf(vec![Codec::Opus]));
        // G.711 is not written: nothing is left to ask for.
        let alaw = stream_wish("src=cam&audio=pcma").unwrap().want;
        assert_eq!(alaw.audio, MediaWant::Skip);
        let only = stream_wish("src=cam&video=h264&audio").unwrap().want;
        assert_eq!(only.video, MediaWant::OneOf(vec![Codec::H264]));
    }

    #[test]
    fn the_tables_go_before_keyframes_and_after_a_hundred_milliseconds() {
        let mut tables = Tables::new();
        assert!(tables.due(Duration::ZERO, false, false), "the first frame carries them");
        tables.last = Some(Duration::from_millis(40));
        assert!(!tables.due(Duration::from_millis(139), false, true));
        assert!(tables.due(Duration::from_millis(140), false, true));
        assert!(!tables.due(Duration::from_millis(900), false, false), "a sound frame is not the clock");
        assert!(tables.due(Duration::from_millis(50), true, true), "a keyframe starts a reader");
    }
}
