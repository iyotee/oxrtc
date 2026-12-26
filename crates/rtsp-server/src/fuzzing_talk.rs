//! The back channel harness: a talker's session as bytes.

use std::time::{Duration, Instant};

use oxrtc_core::{Codec, MediaKind, TalkFormat};
use rtsp_types::headers::REQUIRE;
use rtsp_types::{Method, Request};

use crate::talk_rtp::{Cap, Clock, parse};
use crate::talk_sdp::{MAX_LINES, medias, payload_type_of, query_asks, requires};

/// Header text a request can carry: a value with a control character is not
/// one the framer lets through, so those become spaces.
fn header_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// The audio codecs a speaker may announce, by the fuzzer's choice.
const CODECS: [Codec; 8] =
    [Codec::Pcma, Codec::Pcmu, Codec::L16, Codec::Opus, Codec::G722, Codec::G726, Codec::Aac, Codec::MpegAudio];

/// A talker's session as bytes: up to the first zero byte, the value of a
/// `Require` header (and, as written, a `DESCRIBE` query); after it, the
/// interleaved packets the client sends, each `channel, length (16 bits),
/// bytes`, and the speaker's formats from the first bytes of each.
///
/// Never a panic. A `Require` value names at most four tags back, each of the
/// characters of an option tag and no longer than 64; the back channel is
/// served only when the server offers it; every packet read is a payload of
/// the packet, the clock steps by half the range at most, the cap lets through
/// no more than twice the real time and a second; and the lines of a
/// description, written for any formats, are an SDP that reads back as that
/// many `sendonly` audio media, each with its own control and a payload type
/// that is static only where RFC 3551 has it.
pub fn rtsp_talk(data: &[u8]) -> Result<(), String> {
    let (text, rest) = data.split_at(data.iter().position(|b| *b == 0).unwrap_or(data.len()));
    let text = header_text(text);
    let request = Request::builder(Method::Describe, rtsp_types::Version::V1_0)
        .request_uri(rtsp_types::Url::parse("rtsp://127.0.0.1/cam").map_err(|e| e.to_string())?)
        .header(REQUIRE, text.as_str())
        .build(Vec::new());
    let found = requires(&request);
    for offered in [false, true] {
        let named = found.unsupported(offered);
        if named.len() > 4 {
            return Err(format!("{} tags named for {text:?}", named.len()));
        }
        for tag in &named {
            let clean = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | '/' | '?');
            if tag.len() > 64 || !tag.chars().all(clean) {
                return Err(format!("tag {tag:?} written back for {text:?}"));
            }
        }
        if found.is_served(offered) && (!named.is_empty() || (found.backchannel && !offered)) {
            return Err(format!("{text:?} is served and still names {named:?}"));
        }
    }
    let _ = query_asks(&text);
    packets(rest.get(1..).unwrap_or_default())?;
    lines(rest)
}

fn packets(mut rest: &[u8]) -> Result<(), String> {
    let (mut clock, mut cap, start) = (Clock::default(), Cap::new(8000), Instant::now());
    let (mut last, mut count, mut first) = (None, 0u64, None);
    while let [channel, hi, lo, tail @ ..] = rest {
        let len = (usize::from(*hi) << 8 | usize::from(*lo)) % 400;
        let (packet, after) = tail.split_at(len.min(tail.len()));
        rest = after;
        count += 1;
        let Ok(rtp) = parse(packet) else { continue };
        if rtp.payload.len() > packet.len() {
            return Err(format!("a payload of {} in a packet of {}", rtp.payload.len(), packet.len()));
        }
        let pts = clock.extend(rtp.timestamp);
        if last.is_some_and(|before: i64| (pts - before).abs() > i64::from(u32::MAX / 2) + 1) {
            return Err(format!("the clock moved from {last:?} to {pts}"));
        }
        last = Some(pts);
        // Packets a few microseconds apart: sound sent at a thousand times real time.
        let now = start + Duration::from_micros(count * (1 + u64::from(*channel)));
        let (since, first_pts) = *first.get_or_insert((now, pts));
        if cap.allows(now, pts) {
            let media_ms = (pts - first_pts).max(0) * 1000 / 8000;
            let real_ms = i64::try_from(now.duration_since(since).as_millis()).unwrap_or(i64::MAX);
            if media_ms > real_ms.saturating_mul(2).saturating_add(1000) {
                return Err(format!("{media_ms} ms of sound let through {real_ms} ms after the first packet"));
            }
        }
    }
    Ok(())
}

fn lines(rest: &[u8]) -> Result<(), String> {
    let formats: Vec<TalkFormat> = rest
        .chunks(5)
        .take(MAX_LINES)
        .map(|chunk| {
            let byte = |i: usize| chunk.get(i).copied().unwrap_or(0);
            let codec = CODECS.get(usize::from(byte(0)) % CODECS.len()).copied().unwrap_or(Codec::Pcma);
            let rate = [8000, 16_000, 44_100, 48_000].get(usize::from(byte(1)) % 4).copied().unwrap_or(8000);
            let mut format = TalkFormat::new(codec, rate, 1 + u16::from(byte(2) % 2));
            if byte(3) % 2 == 1 {
                format = format.with_ptime(u16::from(byte(4)));
            }
            format
        })
        .collect();
    if formats.is_empty() {
        return Ok(());
    }
    let sdp = crate::sdp::describe_with(&[], None, None, None, medias(&formats, 1));
    let text = String::from_utf8_lossy(&sdp).into_owned();
    let session = sdp_types::Session::parse(&sdp).map_err(|e| format!("{e}: {text}"))?;
    if session.medias.len() != formats.len() {
        return Err(format!("{} lines written, {} read back: {text}", formats.len(), session.medias.len()));
    }
    for (place, (media, format)) in session.medias.iter().zip(&formats).enumerate() {
        let sends = media.attributes.iter().any(|a| a.attribute == "sendonly");
        let control = media.get_first_attribute_value("control").flatten();
        let static_type = payload_type_of(format, place) < 96;
        let announced = media.fmt.parse::<u8>().is_ok_and(|pt| pt == payload_type_of(format, place));
        if media.media != MediaKind::Audio.as_str() || !sends || !announced {
            return Err(format!("line {place} is not a sendonly audio media of its type: {text}"));
        }
        if control != Some(format!("trackID={}", place + 1).as_str()) {
            return Err(format!("line {place} has control {control:?}: {text}"));
        }
        if static_type && !matches!(format.codec, Codec::Pcma | Codec::Pcmu | Codec::G722 | Codec::L16) {
            return Err(format!("{:?} got a static payload type: {text}", format.codec));
        }
    }
    Ok(())
}
