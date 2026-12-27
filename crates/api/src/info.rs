//! The `StreamInfo` JSON of `GET /api/streams`, in go2rtc's shape.

use oxrtc_core::{Codec, MediaKind, MediaWant, SourceSnapshot, SourceState, StreamSnapshot, TrackInfo, Want};
use serde::Serialize;

/// One stream, as openIVR reads it, plus `sources` (oxrtc only).
#[derive(Debug, Serialize)]
pub(crate) struct StreamInfo {
    producers: Vec<Producer>,
    consumers: Vec<Consumer>,
    /// MediaMTX's two words (oxrtc only): the stream has tracks to read, a
    /// slate's included; and a source delivers its own media.
    available: bool,
    online: bool,
    /// Every source in order, running or not: what go2rtc does not show (a
    /// source that keeps failing is no producer there, and says nothing).
    sources: Vec<SourceInfo>,
}

/// One source's state and counters (oxrtc only).
#[derive(Debug, Serialize)]
struct SourceInfo {
    url: String,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    failures: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_frame_age_ms: Option<u64>,
    frames: u64,
    bytes: u64,
    rejected: u64,
    demand: usize,
    /// An alias's stream: the fields above are then the source it reads there.
    #[serde(skip_serializing_if = "Option::is_none")]
    reads: Option<String>,
    /// How the media is carried (`tcp`, `udp`), once the source is connected
    /// and says (oxrtc only; `protocol` of the producer has go2rtc's words).
    #[serde(skip_serializing_if = "Option::is_none")]
    transport: Option<String>,
    /// Media packets received on the current connection, the ones lost by
    /// their sequence numbers, the control (RTCP) packets, and the interarrival
    /// jitter in milliseconds, to the microsecond (oxrtc only; written with
    /// `transport`).
    #[serde(skip_serializing_if = "Option::is_none")]
    rtp_packets: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rtp_lost: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rtcp_packets: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    jitter_ms: Option<f64>,
    /// What a source read over UDP has put back in order, dropped twice-sent
    /// or too-late packets of, and refused (oxrtc only, F13C2; written with
    /// `transport=udp`).
    #[serde(skip_serializing_if = "Option::is_none")]
    rtp_reordered: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rtp_duplicate: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rtp_late: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rtp_dropped: Option<u64>,
    /// Why the connection is carried by TCP though the source began with UDP
    /// (the automatic transport's switch, oxrtc only, F13C3); written only
    /// while it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    transport_fallback: Option<String>,
    /// The client that publishes into the source, while one does (oxrtc
    /// only): a stream's `publisher:` source, taken through the ingest
    /// registry.
    #[serde(skip_serializing_if = "Option::is_none")]
    publisher: Option<PublisherInfo>,
    /// A source this server runs for the stream, not one of its own: the
    /// Motion JPEG transcode of a stream with no JPEG (D46). A client that
    /// sets the stream again from its listing (the web interface's editor)
    /// leaves it out; written only when true.
    #[serde(skip_serializing_if = "is_false")]
    derived: bool,
    /// While a slate runs on the source, or the operator set one (oxrtc
    /// only, F24).
    #[serde(skip_serializing_if = "Option::is_none")]
    slate: Option<SlateInfo>,
}

/// A source's slate: why it runs, since when, what it carries, and the
/// maintenance slate that is set.
#[derive(Debug, Serialize)]
struct SlateInfo {
    /// Whether it runs now: a maintenance slate set while nobody reads the
    /// stream does not.
    active: bool,
    /// `connecting`, `away`, `refused`, `failed` or `forced`.
    cause: &'static str,
    /// When the source went away (when the maintenance slate was set), RFC 3339.
    #[serde(skip_serializing_if = "Option::is_none")]
    since: Option<String>,
    /// What it carries now, as codec names (`h264`, `pcma`), while it runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    shape: Vec<&'static str>,
    /// Its own frames and bytes, never counted in the source's.
    frames: u64,
    bytes: u64,
    runs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    forced: Option<ForcedInfo>,
}

/// The maintenance slate set on the stream (`POST /api/slate`).
#[derive(Debug, Serialize)]
struct ForcedInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    /// When it ends by itself, RFC 3339.
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<String>,
}

fn slate_info(source: &SourceSnapshot) -> Option<SlateInfo> {
    let gap = source.gap.as_ref()?;
    Some(SlateInfo {
        active: gap.active,
        cause: gap.cause.name(),
        since: gap.since.map(crate::hls::playlist::rfc3339),
        shape: if gap.active { source.tracks.iter().map(|t| t.codec.as_str()).collect() } else { Vec::new() },
        frames: gap.frames,
        bytes: gap.bytes,
        runs: gap.runs,
        forced: gap
            .forced
            .as_ref()
            .map(|f| ForcedInfo { text: f.text.clone(), until: f.until.map(crate::hls::playlist::rfc3339) }),
    })
}

/// Who publishes into a source (oxrtc only).
#[derive(Debug, Serialize)]
struct PublisherInfo {
    /// `rtsp`, `rtmp`, `whip`, `srt`...
    protocol: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_addr: Option<String>,
    /// The user it authenticated as.
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<String>,
    /// How long it has held the source.
    age_ms: u64,
}

/// One source as go2rtc lists it: every source of the stream, its `url`
/// (redacted) alone until it has connected, as go2rtc's (Home Assistant
/// compares that `url` with its camera's source to decide whether to set
/// the stream again), then its tracks.
#[derive(Debug, Serialize)]
struct Producer {
    url: String,
    /// The scheme of the source (oxrtc's; go2rtc names the protocol it read).
    #[serde(skip_serializing_if = "Option::is_none")]
    format_name: Option<String>,
    /// The protocol and how it is carried, go2rtc's own words (`rtsp+tcp`),
    /// from what the source says of its connection.
    #[serde(skip_serializing_if = "Option::is_none")]
    protocol: Option<String>,
    /// The peer's address as connected, go2rtc's `remote_addr`.
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_addr: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    medias: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    receivers: Vec<Receiver>,
    /// Bytes received from it since the stream was created.
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes_recv: Option<u64>,
}

#[derive(Debug, Serialize)]
struct Receiver {
    codec: CodecInfo,
    #[serde(skip_serializing_if = "is_zero")]
    packets: u64,
}

#[derive(Debug, Serialize)]
struct CodecInfo {
    codec_name: String,
    codec_type: &'static str,
    clock_rate: u32,
    /// An audio track's rate and channels, as go2rtc names them.
    #[serde(skip_serializing_if = "Option::is_none")]
    sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    channels: Option<u16>,
}

#[derive(Debug, Serialize)]
struct Consumer {
    format_name: String,
    medias: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_addr: Option<String>,
    /// For a push: its protocol and its destination, redacted (go2rtc's
    /// names).
    #[serde(skip_serializing_if = "Option::is_none")]
    protocol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    /// The `User-Agent` of its request, as go2rtc lists it.
    #[serde(skip_serializing_if = "Option::is_none")]
    user_agent: Option<String>,
    /// The queue budget it reads with, `live` or `recorder` (oxrtc only):
    /// what a reader's `queue=` got it, and so how far behind it may fall.
    queue: &'static str,
    /// Delivered, and lost because the consumer fell behind its queue budget
    /// (oxrtc only).
    frames: u64,
    bytes: u64,
    dropped: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}

use crate::codecs::sdp_name;

/// `video, recvonly, H265` / `audio, recvonly, PCMA/16000` / `audio, recvonly, OPUS/48000/2`.
fn producer_media(track: &TrackInfo) -> String {
    let mut line = format!("{}, recvonly, {}", track.kind.as_str(), sdp_name(track.codec));
    if track.clock_rate != 0 && track.clock_rate != 90_000 {
        line.push_str(&format!("/{}", track.clock_rate));
    }
    if track.channels >= 2 {
        line.push_str(&format!("/{}", track.channels));
    }
    line
}

fn consumer_media(kind: MediaKind, codec: Option<Codec>) -> String {
    match codec {
        Some(codec) => format!("{}, sendonly, {}", kind.as_str(), sdp_name(codec)),
        None => format!("{}, sendonly", kind.as_str()),
    }
}

fn codec_info(track: &TrackInfo) -> CodecInfo {
    let audio = track.kind == MediaKind::Audio;
    CodecInfo {
        codec_name: crate::ffname::ffmpeg_name(track),
        codec_type: track.kind.as_str(),
        clock_rate: track.clock_rate,
        sample_rate: audio.then_some(track.clock_rate).filter(|rate| *rate != 0),
        channels: audio.then_some(track.channels).filter(|channels| *channels != 0),
    }
}

/// What a preload consumer lists: per wanted kind, the codec it got once its
/// tracks are known (a kind it did not get is left out), else the codec it
/// asked for.
pub(crate) fn preload_medias(want: &Want, tracks: Option<&[TrackInfo]>) -> Vec<String> {
    MediaKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let wish = want.get(kind);
            if !wish.is_wanted() {
                return None;
            }
            let got = tracks.and_then(|t| t.iter().find(|t| t.kind == kind && wish.accepts(t.codec)));
            let codec = match (got, wish) {
                (Some(track), _) => Some(track.codec),
                // Tracks known and none of this kind: not held, not listed.
                (None, _) if tracks.is_some() => return None,
                (None, MediaWant::OneOf(codecs)) => codecs.first().copied(),
                (None, _) => None,
            };
            Some(consumer_media(kind, codec))
        })
        .collect()
}

/// The JSON of one stream. `own` is how many of its sources are the
/// stream's own (`Stream::specs`): the snapshot lists its derived streams'
/// after them. `preload` is what the stream's preload lists, if it has one.
pub(crate) fn stream_info(snapshot: &StreamSnapshot, own: usize, preload: Option<&[String]>) -> StreamInfo {
    let producers = snapshot
        .sources
        .iter()
        .map(|s| {
            // A slate's tracks are not a producer's: a client that asks which
            // cameras deliver (openIVR, Home Assistant) must not read a slate
            // as one that does.
            if (!matches!(s.state, SourceState::Running | SourceState::Publishing) && s.tracks.is_empty())
                || s.slate_active()
            {
                return Producer {
                    url: s.url.clone(),
                    format_name: None,
                    protocol: None,
                    remote_addr: None,
                    medias: Vec::new(),
                    receivers: Vec::new(),
                    bytes_recv: None,
                };
            }
            Producer {
                url: s.url.clone(),
                // A client's publication is named by its protocol, as go2rtc
                // names the protocol it read.
                format_name: match &s.publisher {
                    Some(publisher) => Some(publisher.protocol.to_owned()),
                    None => s.url.split_once(':').map(|(scheme, _)| scheme.to_ascii_lowercase()),
                },
                protocol: s.detail.as_ref().and_then(|d| d.protocol.clone()),
                // The peer of the connection, or the client that publishes.
                remote_addr: s
                    .detail
                    .as_ref()
                    .and_then(|d| d.peer.clone())
                    .or_else(|| s.publisher.as_ref().and_then(|p| p.remote.clone())),
                medias: s.tracks.iter().map(producer_media).collect(),
                receivers: s
                    .tracks
                    .iter()
                    .enumerate()
                    .map(|(i, t)| Receiver {
                        codec: codec_info(t),
                        packets: s.track_frames.get(i).copied().unwrap_or(0),
                    })
                    .collect(),
                bytes_recv: Some(s.bytes),
            }
        })
        .collect();
    let consumers = snapshot
        .consumers
        .iter()
        .map(|c| Consumer {
            format_name: c.kind.clone(),
            medias: match (c.kind.as_str(), preload) {
                ("preload", Some(medias)) => medias.to_vec(),
                _ => Vec::new(),
            },
            remote_addr: c.remote.clone(),
            protocol: c.protocol.clone(),
            url: c.url.clone(),
            user_agent: c.user_agent.clone(),
            queue: c.class.as_str(),
            frames: c.frames,
            bytes: c.bytes,
            dropped: c.dropped,
        })
        .collect();
    let sources = snapshot
        .sources
        .iter()
        .enumerate()
        .map(|(index, s)| SourceInfo {
            url: s.url.clone(),
            state: s.state.as_str(),
            // A driver's error may quote a URL (FFmpeg does): redacted too.
            error: s.last_error.as_deref().map(oxrtc_core::spec::redact),
            failures: s.failures,
            last_frame_age_ms: s.last_frame_age.map(|age| u64::try_from(age.as_millis()).unwrap_or(u64::MAX)),
            frames: s.frames,
            bytes: s.bytes,
            rejected: s.rejected,
            demand: s.demand,
            reads: s.reads.clone(),
            transport: s.detail.as_ref().and_then(|d| d.transport.clone()),
            rtp_packets: s.detail.as_ref().map(|d| d.packets),
            rtp_lost: s.detail.as_ref().map(|d| d.lost),
            rtcp_packets: s.detail.as_ref().map(|d| d.control_packets),
            jitter_ms: s.detail.as_ref().map(|d| d.jitter_us as f64 / 1000.0),
            rtp_reordered: s.detail.as_ref().and_then(|d| d.udp).map(|u| u.reordered),
            rtp_duplicate: s.detail.as_ref().and_then(|d| d.udp).map(|u| u.duplicate),
            rtp_late: s.detail.as_ref().and_then(|d| d.udp).map(|u| u.late),
            rtp_dropped: s.detail.as_ref().and_then(|d| d.udp).map(|u| u.dropped),
            transport_fallback: s.detail.as_ref().and_then(|d| d.fallback.clone()),
            publisher: s.publisher.as_ref().map(|p| PublisherInfo {
                protocol: p.protocol,
                remote_addr: p.remote.clone(),
                user: p.user.clone(),
                age_ms: u64::try_from(p.age.as_millis()).unwrap_or(u64::MAX),
            }),
            // A publisher the ingest registry added to the stream goes with
            // its client: a client that sets the stream again from its
            // listing leaves it out.
            derived: index >= own || s.publisher.as_ref().is_some_and(|p| p.transient),
            slate: slate_info(s),
        })
        .collect();
    StreamInfo { producers, consumers, available: snapshot.available(), online: snapshot.online(), sources }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_lines() {
        assert_eq!(producer_media(&TrackInfo::video(Codec::H265)), "video, recvonly, H265");
        assert_eq!(producer_media(&TrackInfo::audio(Codec::Pcma, 16_000, 1)), "audio, recvonly, PCMA/16000");
        assert_eq!(producer_media(&TrackInfo::audio(Codec::Opus, 48_000, 2)), "audio, recvonly, OPUS/48000/2");
        let want = Want::from_query("audio=opus").unwrap();
        assert_eq!(preload_medias(&want, None), vec!["audio, sendonly, OPUS"]);
        let want = Want::from_query("video&audio=opus").unwrap();
        let tracks = [TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Opus, 48_000, 2)];
        assert_eq!(preload_medias(&want, Some(&tracks)), vec!["video, sendonly, H264", "audio, sendonly, OPUS"]);
        assert_eq!(preload_medias(&Want::from_query("video").unwrap(), None), vec!["video, sendonly"]);
    }
}
