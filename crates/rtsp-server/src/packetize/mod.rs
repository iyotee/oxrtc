//! Frames to RTP packets, framed for TCP interleaving, and RTCP sender reports.
//!
//! H.264 (RFC 6184) as single NAL units and FU-A, H.265 (RFC 7798) as single
//! NAL units and FU, Motion JPEG as RFC 2435 (`crate::jpeg` reads the file's
//! markers), AAC as RFC 3640 `AAC-hbr` with one AU header, the other audio
//! codecs one frame per packet (G.711 and L16 split on sample bounds when a
//! frame exceeds the payload size).
//!
//! MPEG-4 Visual as RFC 3016, MPEG-1/2 video and MPEG audio as RFC 2250,
//! AC-3 and E-AC-3 as RFC 4184 and RFC 4598 (F30 MPG4): a frame their parsers
//! do not read is not sent, and is counted (`refused`).
//!
//! One file per codec family (F30 CDC2): `h26x`, `aac`, `samples`, `opus`,
//! `jpeg`, `mpeg4v`, `mpeg12v`, `mpa`, `ac3`. Each holds a [`Payloader`] and a [`Family`] row (what it sends, its
//! `a=fmtp`, its static payload type, whether it can be published), and each is
//! one line of [`FAMILIES`]: a lane that carries a new codec adds a file and a
//! line here, and edits no match of this one.
//!
//! RTP time is the hub's timeline ([`oxrtc_core::timeline`]) plus a random
//! offset: it never jumps when a source restarts. A track's first packet
//! comes after a sender report that dates it by when its frame was received
//! ([`Frame::received`]: a frame of the cached GOP by when it entered oxrtc,
//! not by when this reader got it); every later report follows from that
//! one along the timeline. A reader that dates packets by the reports (FFmpeg,
//! as soon as a stream has two tracks) then places picture and sound by the
//! same clock from the first packet on - before, it dated each track from its
//! own first packet until the first periodic report, 5 s later, moved them.

mod aac;
mod ac3;
mod h26x;
mod jpeg;
mod mpa;
mod mpeg12v;
mod mpeg4v;
mod opus;
mod refused;
mod samples;

use std::fmt::Write as _;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::BytesMut;
use oxrtc_core::timeline::ticks;
use oxrtc_core::{Carry, Codec, CodecParams, Frame, TrackInfo};
use tokio::time::Instant;

use crate::wire::interleaved_header;

/// Largest RTP payload by default: fits a 1500-byte MTU with room for tunnels.
pub(crate) const MAX_PAYLOAD: usize = 1200;
/// The smallest `rtsp.pkt_size` that carries every codec (a JPEG's first
/// fragment with its tables and a fragmented NAL's headers fit).
pub const MIN_PKT_SIZE: usize = 188;
/// The largest: an Ethernet frame less its IP, UDP and RTP headers.
pub const MAX_PKT_SIZE: usize = 1460;

pub(crate) const RTP_HEADER: usize = 12;
/// Seconds between 1900 (NTP) and 1970 (Unix).
const NTP_UNIX_OFFSET: u64 = 2_208_988_800;

/// What one codec family does to a frame: the RTP packets of it, written
/// through `rtp`. Returns how many packets were written (none: the frame is
/// not sent, and no sender report goes before it).
pub(crate) trait Payloader: std::fmt::Debug + Send {
    /// Appends the packets of `frame`, all dated `ts`, to `out`.
    fn frame(&mut self, frame: &Frame, params: &CodecParams, ts: u32, rtp: &mut Rtp, out: &mut BytesMut) -> usize;
}

/// One codec family of the RTSP server: the codecs it serves, and everything
/// the server decides per codec. A family is a file of this module.
pub(crate) struct Family {
    /// The core codecs the family serves.
    pub(crate) codecs: &'static [Codec],
    /// A payloader for a track of the family.
    pub(crate) payloader: fn(&TrackInfo) -> Box<dyn Payloader>,
    /// The static payload type (RFC 3551) a track has, if it has one.
    pub(crate) static_type: fn(&TrackInfo) -> Option<u8>,
    /// The `a=fmtp` value of a track, if it has one.
    pub(crate) fmtp: fn(&TrackInfo) -> Option<String>,
    /// Whether a track of these codecs can be published into this server
    /// (`ANNOUNCE`).
    pub(crate) publishable: bool,
}

/// Every family: add a file, add its line.
const FAMILIES: &[&Family] = &[
    &h26x::FAMILY,
    &aac::FAMILY,
    &samples::FAMILY,
    &opus::FAMILY,
    &jpeg::FAMILY,
    &mpeg4v::FAMILY,
    &mpeg12v::FAMILY,
    &mpa::FAMILY,
    &ac3::FAMILY,
];

/// The codecs this server does not packetize yet, each with the reason (and
/// the lane that adds it).
const UNSUPPORTED: &[(Codec, &str)] = &[
    (Codec::Vp8, "no VP8 payloader yet (F30 WEB4)"),
    (Codec::Vp9, "no VP9 payloader yet (F30 WEB4)"),
    (Codec::Av1, "no AV1 payloader yet (F30 WEB4)"),
    (Codec::G722, "no G.722 payloader yet (F30 AUD2)"),
    (Codec::G726, "no G.726 payloader yet (F30 AUD3)"),
    (Codec::Flac, "FLAC has no RTP payload format; it is served in containers only"),
    (Codec::L8, "no L8 payloader yet (F30 AUD4)"),
    (Codec::L24, "no L24 payloader yet (F30 AUD4)"),
    (Codec::Klv, "no KLV payloader yet (F30 MPG7)"),
    (Codec::PassVideo, "pass-through of unknown video is F30 CDC7"),
    (Codec::PassAudio, "pass-through of unknown sound is F30 CDC7"),
    (Codec::PassData, "pass-through of unknown metadata is F30 CDC7"),
];

/// The family of `codec`, if the server packetizes it.
pub(crate) fn family(codec: Codec) -> Option<&'static Family> {
    FAMILIES.iter().copied().find(|family| family.codecs.contains(&codec))
}

/// Whether the server packetizes `codec`, or why not.
pub fn carries(codec: Codec) -> Carry {
    match family(codec) {
        Some(_) => Carry::Yes,
        None => Carry::from_tables(codec, &[], UNSUPPORTED),
    }
}

/// Whether a client may publish a track of `codec` into this server
/// (`ANNOUNCE`), or why not.
pub fn accepts_publish(codec: Codec) -> Carry {
    match family(codec) {
        Some(family) if family.publishable => Carry::Yes,
        Some(_) => Carry::No("served to readers, but a publisher cannot send it yet"),
        None => carries(codec),
    }
}

/// Upper-case hexadecimal, as `profile-level-id` and `config` are written.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02X}");
        s
    })
}

/// The RTP payload type of a track: the static one a family gives it (JPEG,
/// 8 kHz mono G.711), a dynamic one otherwise.
pub(crate) fn payload_type(index: usize, track: &TrackInfo) -> u8 {
    family(track.codec)
        .and_then(|family| (family.static_type)(track))
        .unwrap_or_else(|| 96u8.saturating_add(u8::try_from(index).unwrap_or(u8::MAX)).min(127))
}

/// The RTP header state of one track of one reader: what every payloader
/// writes its packets through.
#[derive(Debug)]
pub(crate) struct Rtp {
    payload_type: u8,
    ssrc: u32,
    seq: u16,
    channel: u8,
    packets: u32,
    octets: u32,
    /// Largest RTP payload a payloader writes ([`MAX_PAYLOAD`] unless
    /// `rtsp.pkt_size` says).
    pub(crate) max_payload: usize,
}

impl Rtp {
    /// Writes one interleaved RTP packet made of `parts`.
    pub(crate) fn packet(&mut self, out: &mut BytesMut, ts: u32, marker: bool, parts: &[&[u8]]) -> bool {
        let payload: usize = parts.iter().map(|p| p.len()).sum();
        if !interleaved_header(out, self.channel, RTP_HEADER + payload) {
            return false;
        }
        out.extend_from_slice(&[0x80, (u8::from(marker) << 7) | (self.payload_type & 0x7f)]);
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&ts.to_be_bytes());
        out.extend_from_slice(&self.ssrc.to_be_bytes());
        for part in parts {
            out.extend_from_slice(part);
        }
        self.seq = self.seq.wrapping_add(1);
        self.packets = self.packets.wrapping_add(1);
        self.octets = self.octets.wrapping_add(u32::try_from(payload).unwrap_or(u32::MAX));
        true
    }
}

/// The RTP state of one track of one reader.
#[derive(Debug)]
pub(crate) struct Packetizer {
    payloader: Option<Box<dyn Payloader>>,
    rtp: Rtp,
    clock_rate: u32,
    initial_seq: u16,
    ts_offset: u32,
    rtcp_channel: u8,
    /// The timeline time of the last frame sent.
    last_pts: i64,
    /// The first frame sent: its timeline time and the wall-clock time it was
    /// received. Every sender report is derived from it.
    first: Option<(i64, SystemTime)>,
}

impl Packetizer {
    /// A packetizer sending on interleaved `channel` (RTCP on `channel + 1`),
    /// with a random SSRC, sequence start and timestamp offset.
    pub(crate) fn new(track: &TrackInfo, payload_type: u8, channel: u8) -> Self {
        let seq = fastrand::u16(..);
        Self {
            payloader: family(track.codec).map(|family| (family.payloader)(track)),
            rtp: Rtp {
                payload_type,
                ssrc: fastrand::u32(..),
                seq,
                channel,
                packets: 0,
                octets: 0,
                max_payload: MAX_PAYLOAD,
            },
            clock_rate: track.clock_rate.max(1),
            initial_seq: seq,
            ts_offset: fastrand::u32(..),
            rtcp_channel: channel.wrapping_add(1),
            last_pts: 0,
            first: None,
        }
    }

    /// The same with RTP payloads of at most `bytes`, held to
    /// [`MIN_PKT_SIZE`] to [`MAX_PKT_SIZE`] (`rtsp.pkt_size`, go2rtc's key).
    pub(crate) fn with_max_payload(mut self, bytes: usize) -> Self {
        self.rtp.max_payload = bytes.clamp(MIN_PKT_SIZE, MAX_PKT_SIZE);
        self
    }

    /// Sends the sender reports on `channel` instead of the RTP channel + 1
    /// (a client may choose any pair, `interleaved=4-7`).
    pub(crate) fn with_rtcp_channel(mut self, channel: u8) -> Self {
        self.rtcp_channel = channel;
        self
    }

    /// The interleaved RTP channel.
    pub(crate) fn channel(&self) -> u8 {
        self.rtp.channel
    }

    /// The interleaved RTCP channel.
    pub(crate) fn rtcp_channel(&self) -> u8 {
        self.rtcp_channel
    }

    /// The sequence number of the first packet, for `RTP-Info`.
    pub(crate) fn initial_seq(&self) -> u16 {
        self.initial_seq
    }

    /// The SSRC, for the `Transport` header.
    pub(crate) fn ssrc(&self) -> u32 {
        self.rtp.ssrc
    }

    /// Whether the track's first packet has been written (after its report).
    pub(crate) fn started(&self) -> bool {
        self.first.is_some()
    }

    /// What [`Self::packetize`] wrote for the track's first frame never left
    /// (the reader's queue was full): the next frame is the first again, and
    /// goes after a report of its own.
    pub(crate) fn unsent_first(&mut self) {
        self.first = None;
    }

    /// The RTP timestamp of timeline time `pts`.
    fn rtp_ts(&self, pts: i64) -> u32 {
        // RTP timestamps are the clock modulo 2^32: truncation is the intent.
        self.ts_offset.wrapping_add(pts as u32)
    }

    /// Appends the packets of `frame` to `out`, after a sender report when it
    /// is the track's first. Returns how many RTP packets were written.
    pub(crate) fn packetize(&mut self, frame: &Frame, params: &CodecParams, out: &mut BytesMut) -> usize {
        let ts = self.rtp_ts(frame.pts);
        let start = out.len();
        let first = self.first.is_none().then(|| (frame.pts, wallclock(frame.received)));
        if let Some((_, wall)) = first {
            self.report(wall, ts, out);
        }
        // A codec no family serves (F30 CDC1 named them; each gets its file in a
        // later step): nothing is sent for it, no packet, no report.
        let written = match self.payloader.as_mut() {
            Some(payloader) => payloader.frame(frame, params, ts, &mut self.rtp, out),
            None => 0,
        };
        if written == 0 {
            // Nothing sent: no report either, the next frame is the first.
            out.truncate(start);
            return 0;
        }
        if first.is_some() {
            self.first = first;
        }
        self.last_pts = frame.pts;
        written
    }

    /// Appends an RTCP sender report for `now` (on the RTCP channel). Nothing
    /// before the first packet. Its RTP time follows from the first packet's
    /// report along the timeline, not from when the last packet left: a
    /// camera that delivers in bursts would move it at every report.
    pub(crate) fn sender_report(&self, now: SystemTime, out: &mut BytesMut) {
        let Some((first_pts, first_wall)) = self.first else { return };
        let last_wall = shifted(first_wall, self.last_pts.saturating_sub(first_pts), self.clock_rate);
        let since_last = ticks_between(last_wall, now, self.clock_rate);
        self.report(now, self.rtp_ts(self.last_pts.saturating_add(since_last)), out);
    }

    /// Appends a sender report saying that `wall` is RTP time `rtp`.
    fn report(&self, wall: SystemTime, rtp: u32, out: &mut BytesMut) {
        let unix = wall.duration_since(UNIX_EPOCH).unwrap_or_default();
        // NTP seconds are modulo 2^32 as well.
        let ntp_secs = (unix.as_secs() + NTP_UNIX_OFFSET) as u32;
        let ntp_frac = ((u64::from(unix.subsec_nanos()) << 32) / 1_000_000_000) as u32;
        if !interleaved_header(out, self.rtcp_channel, 28) {
            return;
        }
        out.extend_from_slice(&[0x80, 200, 0, 6]);
        for word in [self.rtp.ssrc, ntp_secs, ntp_frac, rtp, self.rtp.packets, self.rtp.octets] {
            out.extend_from_slice(&word.to_be_bytes());
        }
    }
}

/// The wall-clock time of a monotonic instant.
fn wallclock(at: Instant) -> SystemTime {
    let now = SystemTime::now();
    now.checked_sub(Instant::now().saturating_duration_since(at)).unwrap_or(now)
}

/// `wall` moved by `count` ticks of a `rate` Hz clock (back when negative).
fn shifted(wall: SystemTime, count: i64, rate: u32) -> SystemTime {
    let nanos = u128::from(count.unsigned_abs()) * 1_000_000_000 / u128::from(rate.max(1));
    let span = Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX));
    let moved = if count >= 0 { wall.checked_add(span) } else { wall.checked_sub(span) };
    moved.unwrap_or(wall)
}

/// `later - earlier` in ticks of a `rate` Hz clock, negative when `later` is earlier.
fn ticks_between(earlier: SystemTime, later: SystemTime, rate: u32) -> i64 {
    match later.duration_since(earlier) {
        Ok(ahead) => ticks(ahead, rate),
        Err(behind) => ticks(behind.duration(), rate).saturating_neg(),
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_mpeg;
