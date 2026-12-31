//! The harnesses of what a page's microphone makes this server read: its
//! offer's sending lines and the rewrites they cause ([`whep_offer`]), and
//! the packets it sends ([`mic_rtp`]).

use std::time::{Duration, Instant};

use oxrtc_core::Codec;
use str0m::change::SdpOffer;

use crate::mic_ingest::{BURST_MS, Dropped, Ingest, MAX_PACKET_MS, MAX_PAYLOAD, RATE_NUMERATOR, opus_ms};
use crate::mic_offer::MicLine;
use crate::mic_sdp::{held_tag, only_codec, refuse_lines};
use crate::{MAX_NAMED, OfferedCodecs};

/// Why the codecs of a microphone line are not what a line may list.
fn line_invariants(line: &MicLine) -> Result<(), String> {
    if line.codecs.len() > 16 || line.named.len() > 16 {
        return Err(format!("{} codecs, {} names", line.codecs.len(), line.named.len()));
    }
    for (n, c) in line.codecs.iter().enumerate() {
        let rate = match c.codec {
            Codec::Opus => 48_000,
            Codec::Pcma | Codec::Pcmu => 8000,
            other => return Err(format!("{other:?} is no microphone codec")),
        };
        if c.clock_rate != rate || line.codecs.iter().skip(n + 1).any(|d| d.codec == c.codec) {
            return Err(format!("{c:?} listed wrongly"));
        }
    }
    if line.named.iter().enumerate().any(|(n, name)| line.named.iter().skip(n + 1).any(|m| m == name)) {
        return Err("a codec named twice".into());
    }
    Ok(())
}

/// A WHEP offer, with what its sending lines make: a microphone line whose
/// codecs are the three this server receives, each once; every other
/// sending line refused, by position and once; the refusal written into the
/// offer's text, which str0m must still read, line for line, with exactly
/// those lines disabled and the viewer's codecs unchanged. The same text read
/// as an answer, cut to one codec on each line it names.
pub fn whep_offer(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let Ok(codecs) = OfferedCodecs::from_sdp(text) else { return Ok(()) };
    if codecs.named.len() > MAX_NAMED {
        return Err("too many names".into());
    }
    let mic = &codecs.mic;
    for line in mic.line.iter().chain(&mic.shared) {
        line_invariants(line)?;
    }
    if let (Some(line), Some(shared)) = (&mic.line, &mic.shared)
        && line.index == shared.index
    {
        return Err("one line is both the microphone and the viewer's".into());
    }
    let mut seen = Vec::new();
    for index in &mic.refused {
        if seen.contains(index) || mic.line.as_ref().is_some_and(|l| l.index == *index) {
            return Err(format!("line {index} refused wrongly"));
        }
        seen.push(*index);
    }
    let before = SdpOffer::from_sdp_string(text).map_err(|_| "an offer read once is not read again".to_owned())?;
    let rewritten = refuse_lines(text, &mic.refused);
    let after = SdpOffer::from_sdp_string(&rewritten).map_err(|_| "a refused offer is not read".to_owned())?;
    if before.media_lines.len() != after.media_lines.len() {
        return Err("a line was lost".into());
    }
    // The line that tags the bundle keeps its port: it is made inactive instead.
    let held = held_tag(text, &mic.refused);
    for (index, (old, new)) in before.media_lines.iter().zip(&after.media_lines).enumerate() {
        let refused = mic.refused.contains(&index) && held != Some(index);
        if new.disabled != (old.disabled || refused) {
            return Err(format!("line {index}: disabled {} -> {}, refused {refused}", old.disabled, new.disabled));
        }
    }
    let again =
        OfferedCodecs::from_sdp(&rewritten).map_err(|_| "a refused offer is not read as an offer".to_owned())?;
    if again.video != codecs.video || again.audio != codecs.audio || again.mic.line != mic.line {
        return Err("refusing lines changed what the rest of the offer says".into());
    }
    // As an answer: cutting a line to one codec drops lines of that line
    // alone, and a second cut changes nothing.
    for codec in [Codec::Opus, Codec::Pcma, Codec::Pcmu] {
        for mid in text.lines().filter_map(|l| l.trim_end().strip_prefix("a=mid:")).take(4) {
            let cut = only_codec(text, mid, codec);
            if cut.lines().count() > text.lines().count() || only_codec(&cut, mid, codec) != cut {
                return Err(format!("{codec:?} on {mid}: the cut grew or is not stable"));
            }
        }
    }
    Ok(())
}

/// Takes `n` bytes off the front of `data`.
fn take<'a>(data: &mut &'a [u8], n: usize) -> &'a [u8] {
    let (head, rest) = data.split_at_checked(n.min(data.len())).unwrap_or((data, &[]));
    *data = rest;
    head
}

fn byte(data: &mut &[u8]) -> u8 {
    take(data, 1).first().copied().unwrap_or(0)
}

/// A page's packets as a script: for each, a codec, how long since the last,
/// how far its timestamp moved, and its payload. The line's checks hold: a
/// packet taken has a payload within the bound and a duration the codec
/// states, the sound taken never exceeds the burst and twice the time that
/// passed, the clock never goes backwards, and every packet is counted once.
pub fn mic_rtp(data: &[u8]) -> Result<(), String> {
    let mut data = data;
    let mut ingest = Ingest::new();
    let start = Instant::now();
    let mut now = start;
    let (mut time, mut last_pts) = (u64::from(byte(&mut data)) * 1_000_003, 0i64);
    let (mut taken_ms, mut packets, mut dropped) = (0u64, 0u64, 0u64);
    while !data.is_empty() && packets < 512 {
        packets += 1;
        let codec = match byte(&mut data) % 4 {
            0 => Codec::Opus,
            1 => Codec::Pcma,
            2 => Codec::Pcmu,
            _ => Codec::Aac,
        };
        now += Duration::from_millis(u64::from(byte(&mut data)) * 4);
        let step = u64::from(u16::from_le_bytes([byte(&mut data), byte(&mut data)]));
        time = if byte(&mut data).is_multiple_of(16) { step.wrapping_mul(977) } else { time.wrapping_add(step) };
        let len = usize::from(u16::from_le_bytes([byte(&mut data), byte(&mut data)])) % (MAX_PAYLOAD + 80);
        let payload = take(&mut data, len);
        let rate = if codec == Codec::Opus { 48_000 } else { 8000 };
        match ingest.check(now, codec, rate, time, payload) {
            Ok(taken) => {
                if payload.is_empty() || payload.len() > MAX_PAYLOAD || taken.ms == 0 {
                    return Err(format!("a packet of {} bytes, {} ms taken", payload.len(), taken.ms));
                }
                if codec == Codec::Opus && opus_ms(payload).is_none_or(|ms| ms > MAX_PACKET_MS) {
                    return Err("an Opus packet taken that states no duration within the bound".into());
                }
                if taken.pts < last_pts {
                    return Err(format!("the clock went back from {last_pts} to {}", taken.pts));
                }
                last_pts = taken.pts;
                taken_ms += u64::from(taken.ms);
            }
            Err(Dropped::Size | Dropped::Malformed | Dropped::Rate) => dropped += 1,
        }
        let elapsed = now.saturating_duration_since(start).as_millis() as u64;
        if taken_ms > BURST_MS + elapsed * u64::from(RATE_NUMERATOR) + u64::from(MAX_PACKET_MS) {
            return Err(format!("{taken_ms} ms of sound taken in {elapsed} ms"));
        }
    }
    let stats = ingest.stats();
    let counted = stats.taken + stats.oversize + stats.too_fast + stats.malformed;
    if counted != packets || stats.taken + dropped != packets {
        return Err(format!("{packets} packets, {counted} counted, {dropped} dropped"));
    }
    Ok(())
}
