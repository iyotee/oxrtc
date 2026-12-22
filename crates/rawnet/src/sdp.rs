//! A minimal SDP reader (RFC 8866) for what a listening RTP source needs to
//! know: the media sections, their payload types (`rtpmap`, `fmtp`), the
//! multicast group of a `c=` line and the sender a `source-filter` names.
//!
//! This is not the RTSP server's parser: protocol crates do not depend on each
//! other, and a source the operator wrote in a file is not a client's
//! ANNOUNCE. It is bounded (8 KiB, 8 media sections, 32 payload types a
//! section, 1 KiB a `fmtp`) and refuses what it does not understand with a
//! message that names the line, never its text.

use std::net::IpAddr;

use thiserror::Error;

/// The longest SDP read, in bytes.
pub const MAX_SDP_BYTES: usize = 8 * 1024;
/// The most media sections read.
pub const MAX_MEDIAS: usize = 8;
/// The most payload types one media section lists.
pub const MAX_FORMATS: usize = 32;
/// The longest `fmtp` parameter text kept.
pub const MAX_FMTP_BYTES: usize = 1024;

/// Why an SDP was refused.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SdpError {
    /// Longer than [`MAX_SDP_BYTES`].
    #[error("the SDP is over {MAX_SDP_BYTES} bytes")]
    TooLong,
    /// More than [`MAX_MEDIAS`] media sections.
    #[error("the SDP has more than {MAX_MEDIAS} media sections")]
    TooManyMedias,
    /// Not UTF-8 text.
    #[error("the SDP is not text")]
    NotText,
    /// A line that is not an SDP line, or one that is wrong.
    #[error("SDP line {line}: {what}")]
    Line {
        /// The line, counted from 1.
        line: usize,
        /// What is wrong with it.
        what: &'static str,
    },
    /// No `m=` line.
    #[error("the SDP has no media section")]
    NoMedia,
}

/// One payload type of a media section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Format {
    /// The payload type (0 to 127).
    pub pt: u8,
    /// The encoding name of the `rtpmap`, as written (a static type that has no
    /// `rtpmap` has the name of RFC 3551's table).
    pub encoding: String,
    /// The clock rate.
    pub clock_rate: u32,
    /// The channels of an audio encoding, when written.
    pub channels: Option<u16>,
    /// The `fmtp` parameters, when there are any.
    pub fmtp: Option<String>,
}

/// One media section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    /// `video`, `audio` or whatever the line says (lower case).
    pub kind: String,
    /// The port of the `m=` line (the port a receiver listens on).
    pub port: u16,
    /// Whether the transport protocol is plain RTP (`RTP/AVP`, `RTP/AVPF`):
    /// encrypted RTP (`RTP/SAVP`) and the other protocols are not read.
    pub plain_rtp: bool,
    /// The payload types in the order the line lists them.
    pub formats: Vec<Format>,
    /// The group of this section's own `c=` line.
    pub group: Option<IpAddr>,
}

/// What an SDP says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Sdp {
    /// The media sections in order.
    pub medias: Vec<Media>,
    /// The session's `c=` address, when it is a multicast group.
    pub group: Option<IpAddr>,
    /// The sender a `source-filter` of mode `incl` names (a source-specific
    /// multicast session).
    pub source: Option<IpAddr>,
}

/// The encodings RFC 3551 gives a static payload type: name, clock, channels.
fn static_format(pt: u8) -> Option<(&'static str, u32, Option<u16>)> {
    match pt {
        0 => Some(("PCMU", 8000, Some(1))),
        8 => Some(("PCMA", 8000, Some(1))),
        10 => Some(("L16", 44_100, Some(2))),
        11 => Some(("L16", 44_100, Some(1))),
        26 => Some(("JPEG", 90_000, None)),
        _ => None,
    }
}

/// The address of a `c=` line (`IN IP4 239.1.2.3/16`) when it is a multicast
/// group; a unicast address is the sender's own and says nothing here.
fn connection(value: &str) -> Result<Option<IpAddr>, &'static str> {
    let mut words = value.split_whitespace();
    let (Some("IN"), Some(family), Some(address), None) = (words.next(), words.next(), words.next(), words.next())
    else {
        return Err("a connection line is `c=IN IP4 address`");
    };
    let host = address.split('/').next().unwrap_or_default();
    let ip: IpAddr = host.parse().map_err(|_| "the connection address is not an IP address")?;
    if matches!((family, ip), ("IP4", IpAddr::V6(_)) | ("IP6", IpAddr::V4(_))) || !matches!(family, "IP4" | "IP6") {
        return Err("the connection address is not of the family it says");
    }
    Ok(ip.is_multicast().then_some(ip))
}

/// A media line: `m=video 5004 RTP/AVP 96 97`.
fn media_line(value: &str) -> Result<Media, &'static str> {
    let mut words = value.split_whitespace();
    let kind = words.next().ok_or("a media line is `m=kind port protocol formats`")?;
    let port = words.next().ok_or("a media line has no port")?;
    let protocol = words.next().ok_or("a media line has no protocol")?;
    let port: u16 = port.split('/').next().unwrap_or_default().parse().map_err(|_| "the port is not a port")?;
    let plain_rtp = protocol.eq_ignore_ascii_case("RTP/AVP") || protocol.eq_ignore_ascii_case("RTP/AVPF");
    let mut formats = Vec::new();
    if plain_rtp {
        for word in words {
            if formats.len() >= MAX_FORMATS {
                return Err("too many payload types on a media line");
            }
            let pt: u8 = word.parse().ok().filter(|pt| *pt < 128).ok_or("a payload type is 0 to 127")?;
            let (encoding, clock_rate, channels) = static_format(pt).unwrap_or(("", 0, None));
            formats.push(Format { pt, encoding: encoding.to_owned(), clock_rate, channels, fmtp: None });
        }
    }
    Ok(Media { kind: kind.to_ascii_lowercase(), port, plain_rtp, formats, group: None })
}

/// `a=rtpmap:96 H264/90000` or `a=rtpmap:97 opus/48000/2`.
fn rtpmap(format: &mut Format, value: &str) -> Result<(), &'static str> {
    let (_, map) = value.split_once(char::is_whitespace).ok_or("an rtpmap is `pt encoding/clock`")?;
    let mut parts = map.trim().split('/');
    let encoding = parts.next().filter(|name| !name.is_empty()).ok_or("an rtpmap names no encoding")?;
    let clock: u32 =
        parts.next().and_then(|c| c.trim().parse().ok()).filter(|c| *c > 0).ok_or("an rtpmap has no clock rate")?;
    let channels = match parts.next() {
        Some(text) => Some(text.trim().parse::<u16>().ok().filter(|c| *c > 0).ok_or("the channels are not a number")?),
        None => None,
    };
    format.encoding = encoding.to_owned();
    format.clock_rate = clock;
    format.channels = channels;
    Ok(())
}

/// The payload type an attribute value starts with (`96 profile-level-id=...`).
fn leading_pt(value: &str) -> Option<u8> {
    value.split_whitespace().next()?.parse().ok()
}

/// `a=source-filter: incl IN IP4 239.1.2.3 192.168.1.5`: the first sender of
/// an `incl` filter, when it names one.
fn source_filter(value: &str) -> Option<IpAddr> {
    let mut words = value.split_whitespace();
    if words.next()? != "incl" || words.next()? != "IN" {
        return None;
    }
    let (_family, _destination) = (words.next()?, words.next()?);
    words.next()?.parse().ok()
}

/// Reads an SDP.
pub fn parse(bytes: &[u8]) -> Result<Sdp, SdpError> {
    if bytes.len() > MAX_SDP_BYTES {
        return Err(SdpError::TooLong);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| SdpError::NotText)?;
    let mut sdp = Sdp::default();
    for (index, raw) in text.split('\n').enumerate() {
        let line = index + 1;
        let raw = raw.trim_end_matches('\r');
        if raw.is_empty() {
            continue;
        }
        let bad = |what| SdpError::Line { line, what };
        let (key, value) = raw.split_once('=').ok_or(bad("not a `x=value` line"))?;
        if key.len() != 1 {
            return Err(bad("not a `x=value` line"));
        }
        match key {
            "m" => {
                if sdp.medias.len() >= MAX_MEDIAS {
                    return Err(SdpError::TooManyMedias);
                }
                sdp.medias.push(media_line(value).map_err(bad)?);
            }
            "c" => {
                let group = connection(value).map_err(bad)?;
                match sdp.medias.last_mut() {
                    Some(media) => media.group = group,
                    None => sdp.group = group,
                }
            }
            "a" => {
                let Some((name, value)) = value.split_once(':') else { continue };
                let value = value.trim();
                match name {
                    "rtpmap" | "fmtp" => {
                        let Some(media) = sdp.medias.last_mut() else { continue };
                        let Some(pt) = leading_pt(value) else {
                            return Err(bad("an attribute without a payload type"));
                        };
                        let Some(format) = media.formats.iter_mut().find(|f| f.pt == pt) else { continue };
                        if name == "rtpmap" {
                            rtpmap(format, value).map_err(bad)?;
                        } else if let Some((_, params)) = value.split_once(char::is_whitespace) {
                            let params = params.trim();
                            if params.len() > MAX_FMTP_BYTES {
                                return Err(bad("an fmtp is over 1 KiB"));
                            }
                            format.fmtp = (!params.is_empty()).then(|| params.to_owned());
                        }
                    }
                    "source-filter" => {
                        if let Some(ip) = source_filter(value) {
                            sdp.source = Some(ip);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if sdp.medias.is_empty() {
        return Err(SdpError::NoMedia);
    }
    Ok(sdp)
}

#[cfg(test)]
#[path = "sdp_tests.rs"]
mod tests;
