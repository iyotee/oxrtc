//! The plan of a listening RTP source, read from its spec:
//! `rtp://0.0.0.0:5004?source=10.0.0.5&interface=all#sdp=<base64url>` or the
//! shorthand `rtp://239.1.2.3:5004#video=h264#audio=opus`.
//!
//! MediaMTX 1.21.3's `udp+rtp://` takes the SDP from its `rtpSDP` key and one
//! port for every media, told apart by payload type. This reads the same, with
//! the SDP in a fragment (a stream's source is one string here), and adds
//! `#audio_port=` because FFmpeg writes one RTP output per stream.

use std::net::{IpAddr, SocketAddr};
use std::num::{NonZeroU16, NonZeroU32};
use std::time::Duration;

use base64::Engine as _;
use oxrtc_core::{Codec, MediaFilter, MediaKind, SourceSpec, SpecError};
use oxrtc_depacketize::DepacketizerSpec;
use oxrtc_net::Interface;

use crate::codec_table::by_encoding;
use crate::sdp::{self, Format};

/// Packets a second a source accepts before it sheds the rest (`#max_pps=`).
pub const DEFAULT_MAX_PPS: u32 = 50_000;
/// The most `#max_pps=` takes.
pub const MAX_MAX_PPS: u32 = 10_000_000;
/// Tracks a source carries (one video, one audio).
pub const MAX_TRACKS: usize = 2;

/// One track a listening source reads.
#[derive(Debug, Clone)]
pub struct TrackPlan {
    /// Which socket carries it: 0 the URL's port, 1 `#audio_port=`.
    pub socket: usize,
    /// The RTP payload type that tells it from the others on its port.
    pub pt: u8,
    /// The codec it carries.
    pub codec: Codec,
    /// What builds its depacketizer.
    pub depacketizer: DepacketizerSpec,
}

/// What a source listens for and how.
#[derive(Debug, Clone)]
pub struct RtpPlan {
    /// The sockets to bind: the URL's address, then `#audio_port=`'s.
    pub addrs: Vec<SocketAddr>,
    /// Only this sender's datagrams (`?source=`, else the SDP's source filter).
    pub source: Option<IpAddr>,
    /// The interface of a group.
    pub interface: Interface,
    /// The receive buffer asked for, in KiB.
    pub rcvbuf_kib: usize,
    /// Datagrams a second accepted per socket.
    pub max_pps: u32,
    /// The tracks, in announcement order (video first).
    pub tracks: Vec<TrackPlan>,
    /// `#timeout=N`: how long the source may stay silent.
    pub timeout: Option<Duration>,
}

pub(crate) fn invalid(what: impl Into<String>) -> SpecError {
    SpecError::Invalid(what.into())
}

/// `host:port` or `[v6]:port` of the target, and its query. `scheme` names the
/// form in the refusal (`rtp`, `udp`).
pub(crate) fn address<'a>(target: &'a str, scheme: &str) -> Result<(SocketAddr, Option<&'a str>), SpecError> {
    let rest =
        target.strip_prefix("//").ok_or_else(|| invalid(format!("a {scheme} source is {scheme}://address:port")))?;
    let (host, query) = match rest.split_once('?') {
        Some((host, query)) => (host, Some(query)),
        None => (rest, None),
    };
    let host = host.trim_end_matches('/');
    let addr: SocketAddr =
        host.parse().map_err(|_| invalid("the address must be an IP address and a port (0.0.0.0:5004)"))?;
    if addr.port() == 0 {
        return Err(invalid("the port must not be 0"));
    }
    Ok((addr, query))
}

/// The value of `key` in a query `a=b&c=d`.
pub(crate) fn query_value<'a>(query: Option<&'a str>, key: &str) -> Option<&'a str> {
    query?.split('&').filter_map(|pair| pair.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v)
}

pub(crate) fn number<T: std::str::FromStr>(raw: &str, what: &str) -> Result<T, SpecError> {
    raw.parse().map_err(|_| invalid(format!("{what} is not a valid number")))
}

/// The format a shorthand names: `video=h264/96`, `audio=opus`, `audio=pcma`.
fn shorthand(kind: &'static str, spec: &SourceSpec) -> Result<Option<Format>, SpecError> {
    let Some(text) = spec.fragment(kind) else { return Ok(None) };
    let (name, pt) = match text.split_once('/') {
        Some((name, pt)) => (name, Some(number::<u8>(pt, "the payload type")?)),
        None => (text, None),
    };
    if pt.is_some_and(|pt| pt > 127) {
        return Err(invalid("a payload type is 0 to 127"));
    }
    let name = name.to_ascii_lowercase();
    let fmtp = spec.fragment(&format!("{kind}_fmtp")).filter(|f| !f.is_empty()).map(str::to_owned);
    let rate = spec.fragment("audio_rate").map(|r| number::<u32>(r, "#audio_rate")).transpose()?;
    let channels = spec.fragment("audio_channels").map(|c| number::<u16>(c, "#audio_channels")).transpose()?;
    // (encoding, default payload type, clock rate, channels)
    let (encoding, default_pt, clock, chans) = match (kind, name.as_str()) {
        ("video", "h264") => ("H264", 96, 90_000, None),
        ("video", "h265" | "hevc") => ("H265", 96, 90_000, None),
        ("video", "mjpeg" | "jpeg") => ("JPEG", 26, 90_000, None),
        ("audio", "opus") => ("opus", 97, 48_000, Some(2)),
        ("audio", "pcma" | "alaw") => ("PCMA", 8, rate.unwrap_or(8000), Some(channels.unwrap_or(1))),
        ("audio", "pcmu" | "ulaw") => ("PCMU", 0, rate.unwrap_or(8000), Some(channels.unwrap_or(1))),
        ("audio", "aac") => ("MPEG4-GENERIC", 97, rate.unwrap_or(48_000), Some(channels.unwrap_or(2))),
        ("audio", "l16") => ("L16", 97, rate.unwrap_or(44_100), Some(channels.unwrap_or(1))),
        _ => {
            return Err(invalid(format!(
                "#{kind}={text}: not an encoding this source reads (h264, h265, mjpeg, opus, pcma, pcmu, aac, l16)"
            )));
        }
    };
    if encoding == "MPEG4-GENERIC" && fmtp.is_none() {
        return Err(invalid(
            "#audio=aac needs #audio_fmtp= with the stream's config=, as an SDP's fmtp has it (or give #sdp=)",
        ));
    }
    Ok(Some(Format {
        pt: pt.unwrap_or(default_pt),
        encoding: encoding.to_owned(),
        clock_rate: clock,
        channels: chans,
        fmtp,
    }))
}

/// A track from a format, or why it is not one.
fn track_of(socket: usize, kind: &str, format: &Format, filter: MediaFilter) -> Option<TrackPlan> {
    let codec = by_encoding(kind, &format.encoding)?;
    if !filter.allows(codec.kind()) {
        return None;
    }
    let depacketizer = DepacketizerSpec {
        media: codec.kind().as_str().to_owned(),
        encoding: format.encoding.to_ascii_lowercase(),
        clock_rate: NonZeroU32::new(format.clock_rate)?,
        channels: format.channels.and_then(NonZeroU16::new),
        fmtp: format.fmtp.clone(),
    };
    Some(TrackPlan { socket, pt: format.pt, codec, depacketizer })
}

impl RtpPlan {
    /// Reads a `rtp:` or `udp+rtp:` spec. `default_rcvbuf_kib` is
    /// `sources.udp_read_buffer_kib`.
    pub fn parse(spec: &SourceSpec, default_rcvbuf_kib: usize) -> Result<Self, SpecError> {
        let (addr, query) = address(spec.target(), "rtp")?;
        let filter = spec.media_filter()?;
        let source = match query_value(query, "source") {
            Some(ip) => Some(ip.parse::<IpAddr>().map_err(|_| invalid("?source= is not an IP address"))?),
            None => None,
        };
        let interface = match query_value(query, "interface") {
            Some(text) => Interface::parse(text).map_err(|e| invalid(e.to_string()))?,
            None => Interface::Default,
        };
        let audio_addr = match spec.fragment("audio_port") {
            Some(port) => {
                let port: u16 = number(port, "#audio_port")?;
                if port == 0 || port == addr.port() {
                    return Err(invalid("#audio_port must be a port other than the URL's"));
                }
                Some(SocketAddr::new(addr.ip(), port))
            }
            None => None,
        };
        let rcvbuf_kib = match spec.fragment("buffer") {
            Some(kib) => {
                let kib: usize = number(kib, "#buffer")?;
                if kib > oxrtc_net::MAX_UDP_READ_BUFFER_KIB {
                    return Err(invalid(format!("#buffer is at most {} KiB", oxrtc_net::MAX_UDP_READ_BUFFER_KIB)));
                }
                kib
            }
            None => default_rcvbuf_kib,
        };
        let max_pps = match spec.fragment("max_pps") {
            Some(pps) => number::<u32>(pps, "#max_pps")?.clamp(1, MAX_MAX_PPS),
            None => DEFAULT_MAX_PPS,
        };
        let timeout = match spec.fragment("timeout") {
            Some(_) => Some(spec.timeout(Duration::ZERO)?),
            None => None,
        };

        let mut tracks: Vec<TrackPlan> = Vec::new();
        let mut sdp_source = None;
        let encoded = spec.fragment("sdp");
        let video = shorthand("video", spec)?;
        let audio = shorthand("audio", spec)?;
        match (encoded, video.is_some() || audio.is_some()) {
            (Some(_), true) => return Err(invalid("#sdp= and #video=/#audio= both describe the media: give one")),
            (None, false) => {
                return Err(invalid(
                    "an rtp source needs to be told its media: #sdp=<base64url of the SDP>, or #video=h264 and/or #audio=opus",
                ));
            }
            _ => {}
        }
        if let Some(encoded) = encoded {
            let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(encoded.trim_end_matches('='))
                .map_err(|_| invalid("#sdp= is not base64url text"))?;
            let sdp = sdp::parse(&bytes).map_err(|e| invalid(e.to_string()))?;
            sdp_source = sdp.source;
            for media in &sdp.medias {
                if !media.plain_rtp {
                    continue;
                }
                let kind = match media.kind.as_str() {
                    "video" => MediaKind::Video,
                    "audio" => MediaKind::Audio,
                    _ => continue,
                };
                if tracks.iter().any(|t| t.codec.kind() == kind) {
                    continue;
                }
                let socket = usize::from(kind == MediaKind::Audio && audio_addr.is_some());
                if let Some(track) = media.formats.iter().find_map(|f| track_of(socket, &media.kind, f, filter)) {
                    tracks.push(track);
                }
            }
        } else {
            for (kind, format) in [("video", video), ("audio", audio)] {
                let Some(format) = format else { continue };
                let socket = usize::from(kind == "audio" && audio_addr.is_some());
                tracks.extend(track_of(socket, kind, &format, filter));
            }
        }
        if tracks.is_empty() {
            return Err(invalid(
                "no media of the description is one this source reads, or #media= leaves them all out",
            ));
        }
        // Video first: track 0 is the one the stall clock follows.
        tracks.sort_by_key(|t| t.codec.kind() != MediaKind::Video);
        let mut addrs = vec![addr];
        addrs.extend(audio_addr);
        if audio_addr.is_some() && tracks.iter().all(|t| t.socket == 0) {
            return Err(invalid("#audio_port= names a port, and the description has no audio"));
        }
        let mut claimed: Vec<(usize, u8)> = Vec::new();
        for track in &tracks {
            if claimed.contains(&(track.socket, track.pt)) {
                return Err(invalid("two media use the same payload type on one port: give #audio_port="));
            }
            claimed.push((track.socket, track.pt));
        }
        Ok(Self { addrs, source: source.or(sdp_source), interface, rcvbuf_kib, max_pps, tracks, timeout })
    }
}

#[cfg(test)]
#[path = "spec_tests.rs"]
mod tests;
