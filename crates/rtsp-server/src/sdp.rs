//! Session descriptions, with `sdp-types`: written for `DESCRIBE`, read from
//! `ANNOUNCE`.

use std::num::{NonZeroU16, NonZeroU32};
use std::time::Duration;

use oxrtc_core::{Codec, CodecParams, G726Packing, MediaKind, TrackInfo};
use sdp_types::{AddrType, Attribute, Connection, Media, NetType, Origin, Session, Time};

use crate::packetize::{family, payload_type};
use oxrtc_depacketize::{DepacketizerSpec, sdp_repair};

/// Whether a track of this codec can be published into this server (`ANNOUNCE`):
/// the server sends Motion JPEG to its readers, and nothing publishes it; a codec
/// no family of `packetize/` serves is refused (a 415 at `ANNOUNCE`) until the
/// step that carries it adds its family.
pub(crate) fn publishable(codec: Codec) -> bool {
    family(codec).is_some_and(|family| family.publishable)
}

/// The control attribute of track `index`, and what `SETUP` URLs end with.
pub(crate) fn control(index: usize) -> String {
    format!("trackID={index}")
}

pub(crate) fn attribute(name: &str, value: impl Into<String>) -> Attribute {
    Attribute { attribute: name.to_owned(), value: Some(value.into()) }
}

pub(crate) fn rtpmap(track: &TrackInfo) -> String {
    let rate = track.clock_rate;
    let ch = track.channels.max(1);
    match track.codec {
        Codec::H264 => format!("H264/{rate}"),
        Codec::H265 => format!("H265/{rate}"),
        Codec::Jpeg => format!("JPEG/{rate}"),
        Codec::Opus => "opus/48000/2".to_owned(),
        Codec::Pcma | Codec::Pcmu if ch == 1 => format!("{}/{rate}", track.codec.as_str().to_ascii_uppercase()),
        Codec::Pcma | Codec::Pcmu => format!("{}/{rate}/{ch}", track.codec.as_str().to_ascii_uppercase()),
        Codec::L16 => format!("L16/{rate}/{ch}"),
        Codec::Aac => format!("mpeg4-generic/{rate}/{ch}"),
        // The names of F30 CDC1's codecs, as RFC 3551, 4175-era and the later payload formats spell them.
        Codec::Vp8 => format!("VP8/{rate}"),
        Codec::Vp9 => format!("VP9/{rate}"),
        Codec::Av1 => format!("AV1/{rate}"),
        Codec::Mpeg4Video => format!("MP4V-ES/{rate}"),
        Codec::Mpeg12Video => format!("MPV/{rate}"),
        Codec::G722 => format!("G722/{rate}"),
        Codec::G726 => match track.params {
            CodecParams::G726 { bits, packing: G726Packing::Aal2 } => {
                format!("AAL2-G726-{}/{rate}", u32::from(bits) * 8)
            }
            CodecParams::G726 { bits, packing: G726Packing::Rfc3551 } => format!("G726-{}/{rate}", u32::from(bits) * 8),
            _ => format!("G726-32/{rate}"),
        },
        Codec::MpegAudio => format!("MPA/{rate}"),
        Codec::Ac3 => format!("AC3/{rate}/{ch}"),
        Codec::Eac3 => format!("EAC3/{rate}/{ch}"),
        Codec::Flac => format!("FLAC/{rate}/{ch}"),
        Codec::L8 => format!("L8/{rate}/{ch}"),
        Codec::L24 => format!("L24/{rate}/{ch}"),
        Codec::Klv => format!("smpte336m/{rate}"),
        Codec::PassVideo | Codec::PassData => match &track.params {
            CodecParams::Pass { encoding, .. } => format!("{encoding}/{rate}"),
            _ => format!("{}/{rate}", track.codec.as_str()),
        },
        Codec::PassAudio => match &track.params {
            CodecParams::Pass { encoding, .. } => format!("{encoding}/{rate}/{ch}"),
            _ => format!("{}/{rate}/{ch}", track.codec.as_str()),
        },
    }
}

/// The `a=fmtp` value of a track: its family's, if the codec has one.
pub(crate) fn fmtp(track: &TrackInfo) -> Option<String> {
    family(track.codec).and_then(|family| (family.fmtp)(track))
}

/// The `a=framerate` value of a video track whose pictures are dated every
/// `interval` (the median gap), come at `rate` (the mean gap that is no
/// pause, a whole number of pictures a second when near one), and sit on
/// `grid` when their dates do.
///
/// A Motion JPEG picture carries no frame rate, and a webcam's over HTTP is
/// dated as it arrives. FFmpeg, reading such a track, waits for 20 pictures
/// to guess one unless told (`-fpsprobesize`; 20 s for a webcam that sends
/// one a second); the relay's FFmpeg is told not to wait (`crates/ffmpeg`,
/// `RELAY_INPUT`), so the rate x264 encodes at is the one said here, or 90000
/// pictures a second when nothing is said, which it turns into pictures of a
/// third of the bits.
///
/// The grid comes first, for any codec: it is what FFmpeg's own guess reads,
/// and where the pictures come evenly it is the pace (the owner's H.265
/// cameras; his webcams on an even minute: the guess read `30/1` and `25/1`
/// of them). The guess takes the step the dates share, so a camera that
/// stamps 25 slots a second and fills one in three (the owner's ESP32: 8
/// pictures a second, dated 80, 120 or 160 ms apart) reads `25/1`; announced
/// at its pace instead, its transcode was encoded at 8 pictures a second and
/// twice the bits (W4 review, D36). It is also the safe side for an encoder
/// that outputs at a constant rate: a camera that fills more slots later is
/// not cut down to the rate it started at.
///
/// With no grid: a coded track (H.264, H.265) is announced at its pace,
/// whatever it is - few cameras write a rate in their parameter sets (the
/// owner's H.265 cameras do not: read without the guess and without this
/// line, their transcode was encoded as 90000 pictures a second, at half the
/// bits). A Motion JPEG track is announced at its rate, however fast (the
/// owner, 2026-11-20: "toujours la cadence", always give x264 the camera's
/// rate). Until then a webcam faster than ten pictures a second was announced
/// only where FFmpeg's guess found a rate, as go2rtc's transcodes have it: a
/// 30-a-second webcam was encoded at 7 Mbit/s on a minute when its pictures
/// came evenly and at 2.9 on the others, by the half second its transcode
/// started in (D36). Nothing for a pace that would read as zero.
fn framerate(
    track: &TrackInfo,
    interval: Option<Duration>,
    rate: Option<Duration>,
    grid: Option<Duration>,
) -> Option<String> {
    // A Motion JPEG track with no rate known says none, not its median gap:
    // where its rate is none (pictures that arrived together, W6 review) the
    // median is a burst's too.
    let unguessed = if track.codec == Codec::Jpeg { rate } else { interval };
    let interval = grid.or(unguessed)?;
    let rate = format!("{:.3}", 1.0 / interval.as_secs_f64());
    rate.parse::<f64>().is_ok_and(|r| r.is_finite() && r > 0.0).then_some(rate)
}

/// The SDP describing `tracks` (already in order, video first), the first
/// video track's pictures coming every `picture_interval` (their median gap)
/// at `rate` (their mean gap that is no pause) when those are known, dated on
/// `grid` when they are ([`framerate`]).
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn describe(
    tracks: &[TrackInfo],
    picture_interval: Option<Duration>,
    rate: Option<Duration>,
    grid: Option<Duration>,
) -> Vec<u8> {
    describe_with(tracks, picture_interval, rate, grid, Vec::new())
}

/// [`describe`] with `extra` medias after the tracks' own: the back channel's
/// lines (`talk_sdp.rs`).
pub(crate) fn describe_with(
    tracks: &[TrackInfo],
    picture_interval: Option<Duration>,
    rate: Option<Duration>,
    grid: Option<Duration>,
    extra: Vec<Media>,
) -> Vec<u8> {
    let first_video = tracks.iter().position(|t| t.kind == MediaKind::Video);
    let mut medias: Vec<Media> = tracks
        .iter()
        .enumerate()
        .map(|(index, track)| {
            let pt = payload_type(index, track);
            let mut attributes = vec![attribute("rtpmap", format!("{pt} {}", rtpmap(track)))];
            if let Some(f) = fmtp(track) {
                attributes.push(attribute("fmtp", format!("{pt} {f}")));
            }
            if first_video == Some(index)
                && let Some(said) = framerate(track, picture_interval, rate, grid)
            {
                attributes.push(attribute("framerate", said));
            }
            attributes.push(attribute("control", control(index)));
            Media {
                media: track.kind.as_str().to_owned(),
                port: 0,
                num_ports: None,
                proto: "RTP/AVP".to_owned(),
                fmt: pt.to_string(),
                media_title: None,
                connections: Vec::new(),
                bandwidths: Vec::new(),
                key: None,
                attributes,
            }
        })
        .collect();
    medias.extend(extra);
    let session = Session {
        origin: Origin {
            username: Some("-".to_owned()),
            sess_id: fastrand::u32(..).to_string(),
            sess_version: 1,
            nettype: NetType::In,
            addrtype: AddrType::Ip4,
            unicast_address: "127.0.0.1".to_owned(),
        },
        session_name: "oxrtc".to_owned(),
        session_description: None,
        uri: None,
        emails: Vec::new(),
        phones: Vec::new(),
        connection: Some(Connection {
            nettype: NetType::In,
            addrtype: AddrType::Ip4,
            connection_address: "0.0.0.0".to_owned(),
        }),
        bandwidths: Vec::new(),
        times: vec![Time { start_time: 0, stop_time: 0, repeats: Vec::new() }],
        time_zones: Vec::new(),
        key: None,
        attributes: vec![attribute("tool", "oxrtc")],
        medias,
    };
    let mut out = Vec::with_capacity(512);
    // Writing into a Vec cannot fail for want of space.
    let _ = session.write(&mut out);
    out
}

/// One usable media of an announced SDP.
#[derive(Debug, Clone)]
pub(crate) struct Announced {
    /// Its `a=control`, if any.
    pub(crate) control: Option<String>,
    /// The track it becomes (without codec parameters: the depacketizer
    /// knows them).
    pub(crate) info: TrackInfo,
    /// How to depacketize it.
    pub(crate) spec: DepacketizerSpec,
}

/// Reads an announced SDP: the medias this server can carry, at most
/// `max_tracks` of them. Others are skipped.
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn parse_announce(body: &[u8], max_tracks: usize) -> Result<Vec<Announced>, String> {
    let report = parse_announce_report(body, max_tracks)?;
    Ok(report
        .media
        .into_iter()
        .filter_map(|medium| if let Medium::Carried(track) = medium { Some(track) } else { None })
        .collect())
}

/// A media of an announced SDP that this server does not carry. Its
/// `SETUP` is still answered (its data dropped), so that a client that sets
/// up every media it announced is not stopped by the one that is not carried.
#[derive(Debug, Clone)]
pub(crate) struct Skipped {
    /// The words that name it (`video vp9`).
    pub(crate) name: String,
    /// Its `a=control`, if any.
    pub(crate) control: Option<String>,
}

/// One media of an announced SDP.
#[derive(Debug, Clone)]
pub(crate) enum Medium {
    /// Carried into the stream.
    Carried(Announced),
    /// Not carried.
    Skipped(Skipped),
}

/// What an announced SDP held, in the order it listed it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Announcement {
    pub(crate) media: Vec<Medium>,
    /// What had to be put right in the text before it could be read
    /// (`oxrtc_depacketize::sdp_repair`), for one log line.
    pub(crate) repaired: Vec<&'static str>,
}

impl Announcement {
    /// The names of the medias that are not carried.
    pub(crate) fn skipped(&self) -> Vec<&str> {
        self.media
            .iter()
            .filter_map(|medium| if let Medium::Skipped(skipped) = medium { Some(skipped.name.as_str()) } else { None })
            .collect()
    }
}

/// Most medias that are not carried one announcement keeps (the SDP is
/// bounded by the request's size, and a client has no use for more).
const MAX_SKIPPED_KEPT: usize = 16;

/// [`parse_announce`] that keeps what it skipped, for the `415` that names
/// it when nothing was usable and for the `SETUP`s of the ones skipped.
pub(crate) fn parse_announce_report(body: &[u8], max_tracks: usize) -> Result<Announcement, String> {
    let repaired = sdp_repair::repair(body);
    if repaired.medias == 0 {
        return Err("bad SDP: no media".to_owned());
    }
    let session = Session::parse(repaired.text.as_bytes()).map_err(|e| format!("bad SDP: {e}"))?;
    let mut report = Announcement { repaired: repaired.notes, ..Announcement::default() };
    let (mut carried, mut skipped) = (0, 0);
    for media in &session.medias {
        match announced(media) {
            Some(track) if carried < max_tracks => {
                carried += 1;
                report.media.push(Medium::Carried(track));
            }
            // A carried media past the bound is skipped like any other.
            _ if skipped < MAX_SKIPPED_KEPT => {
                skipped += 1;
                report.media.push(Medium::Skipped(Skipped { name: name_of(media), control: control_of(media) }));
            }
            _ => {}
        }
    }
    Ok(report)
}

/// The `a=control` of a media: none when it is absent, empty or the
/// aggregate `*` (the session's own URL, which names no track).
fn control_of(media: &Media) -> Option<String> {
    let value = media.attributes.iter().find(|a| a.attribute == "control")?.value.as_deref()?.trim();
    (!value.is_empty() && value != "*").then(|| value.to_owned())
}

/// `video vp9`: the media and its encoding, as far as the SDP says, cut to
/// what is safe to put in an answer.
fn name_of(media: &Media) -> String {
    let pt = media.fmt.split_whitespace().next().unwrap_or_default();
    let encoding = media
        .attributes
        .iter()
        .filter(|a| a.attribute == "rtpmap")
        .filter_map(|a| a.value.as_deref()?.split_once(' '))
        .find(|(key, _)| *key == pt)
        .and_then(|(_, rest)| rest.split('/').next())
        .map_or_else(
            || static_type(pt).map_or_else(|| format!("type {pt}"), |(name, _, _)| name.to_owned()),
            str::to_ascii_lowercase,
        );
    let name: String = format!("{} {encoding}", media.media)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '.' | '_'))
        .take(48)
        .collect();
    name
}

/// The encoding, clock rate and channels RFC 3551 gives a static payload type,
/// for a media that has no `a=rtpmap` for it (FFmpeg and GStreamer write none
/// for the static types; some cameras write none for anything they send as 0
/// or 8). The channels of a type that has none stay unsaid.
fn static_type(pt: &str) -> Option<(&'static str, u32, Option<u16>)> {
    Some(match pt {
        "0" => ("pcmu", 8000, Some(1)),
        "8" => ("pcma", 8000, Some(1)),
        // G.722's RTP clock is 8000 though it samples at 16000 (RFC 3551 4.5.2).
        "9" => ("g722", 8000, Some(1)),
        "10" => ("l16", 44_100, Some(2)),
        "11" => ("l16", 44_100, Some(1)),
        "14" => ("mpa", 90_000, None),
        "26" => ("jpeg", 90_000, None),
        "32" => ("mpv", 90_000, None),
        _ => return None,
    })
}

/// The encodings that name a codec under another spelling than
/// `Codec::parse` knows (RFC 6416's LATM carries AAC).
fn codec_of(encoding: &str) -> Option<Codec> {
    match encoding {
        "mp4a-latm" => Some(Codec::Aac),
        other => Codec::parse(other),
    }
}

/// Whether a transport protocol carries plain RTP: `RTP/AVP`, `RTP/AVPF` (and
/// the profile-less spellings some encoders write). Secure RTP and the
/// DTLS profiles are not readable here.
fn plain_rtp(proto: &str) -> bool {
    let proto = proto.to_ascii_uppercase();
    matches!(proto.as_str(), "RTP/AVP" | "RTP/AVPF" | "AVP" | "RTP") || proto.starts_with("RTP/AVP/")
}

fn announced(media: &Media) -> Option<Announced> {
    let kind = match media.media.as_str() {
        "video" => MediaKind::Video,
        "audio" => MediaKind::Audio,
        _ => return None,
    };
    if !plain_rtp(&media.proto) {
        return None;
    }
    // The first format this server can carry: `m=audio 0 RTP/AVP 0 8 101`
    // lists the encodings the sender could use, and 101 is telephone-event.
    media.fmt.split_whitespace().find_map(|pt| announced_format(media, kind, pt))
}

fn announced_format(media: &Media, kind: MediaKind, pt: &str) -> Option<Announced> {
    let prefixed = |name: &str| {
        media.attributes.iter().filter(|a| a.attribute == name).find_map(|a| {
            let value = a.value.as_deref()?;
            let (key, rest) = value.trim().split_once(char::is_whitespace)?;
            (key == pt).then(|| rest.trim().to_owned())
        })
    };
    let (encoding, clock, channels) = match prefixed("rtpmap") {
        Some(map) => {
            let mut parts = map.split('/');
            let encoding = parts.next()?.trim().to_ascii_lowercase();
            let clock: u32 = parts.next()?.trim().parse().ok()?;
            let channels: Option<u16> = parts.next().and_then(|c| c.trim().parse().ok());
            (encoding, clock, channels)
        }
        None => {
            let (encoding, clock, channels) = static_type(pt)?;
            (encoding.to_owned(), clock, channels)
        }
    };
    let codec = codec_of(&encoding)?;
    if codec.kind() != kind || !publishable(codec) {
        return None;
    }
    let clock_rate = NonZeroU32::new(clock)?;
    let channels = channels.and_then(NonZeroU16::new);
    let info = match kind {
        MediaKind::Video => TrackInfo { clock_rate: clock, ..TrackInfo::video(codec) },
        MediaKind::Audio => TrackInfo::audio(codec, clock, channels.map_or(1, NonZeroU16::get)),
        // Nothing publishes a data track yet (`publishable` refuses them above).
        MediaKind::Data => return None,
    };
    let control = control_of(media);
    let spec = DepacketizerSpec { media: media.media.clone(), encoding, clock_rate, channels, fmtp: prefixed("fmtp") };
    Some(Announced { control, info, spec })
}

#[cfg(test)]
#[path = "sdp_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sdp_corpus_tests.rs"]
mod corpus_tests;
