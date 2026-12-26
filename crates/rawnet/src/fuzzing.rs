//! Harness of the fuzz targets `rtp_sdp` and `rtp_receiver` (`fuzz/`) and of
//! the property tests that run the same code on stable (`fuzzing_tests.rs`).
//!
//! Each returns `Err` naming the invariant that broke; a panic is a defect by
//! itself.

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use base64::Engine as _;
use oxrtc_core::SourceSpec;

pub use crate::fuzzing_udp::udp_source;
use crate::receiver::{REORDER_PACKETS, Receiver};
use crate::sdp::{self, MAX_FMTP_BYTES, MAX_FORMATS, MAX_MEDIAS};
use crate::spec::{MAX_TRACKS, RtpPlan};

/// Any bytes as an SDP, and as the `#sdp=` of a source, and any text as the
/// shorthands of one.
///
/// Read, an SDP has at least one and at most [`MAX_MEDIAS`] media sections of
/// at most [`MAX_FORMATS`] payload types, no `fmtp` over [`MAX_FMTP_BYTES`],
/// and a plan made of it has at most [`MAX_TRACKS`] tracks, one per kind, on
/// distinct payload types of a port; a refusal never repeats the input.
///
/// # Errors
///
/// The invariant that broke.
pub fn sdp(data: &[u8]) -> Result<(), String> {
    match sdp::parse(data) {
        Ok(read) => {
            if read.medias.is_empty() || read.medias.len() > MAX_MEDIAS {
                return Err(format!("{} media sections read", read.medias.len()));
            }
            for media in &read.medias {
                if media.formats.len() > MAX_FORMATS {
                    return Err("too many payload types".into());
                }
                if media.formats.iter().any(|f| f.fmtp.as_ref().is_some_and(|p| p.len() > MAX_FMTP_BYTES)) {
                    return Err("an fmtp over its bound".into());
                }
            }
        }
        Err(refusal) => {
            let said = refusal.to_string();
            if said.len() > 200 || (data.len() > 8 && said.contains(&String::from_utf8_lossy(data).into_owned())) {
                return Err("a refusal that repeats its input".into());
            }
        }
    }
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data);
    for tail in ["", "#audio_port=5006", "#media=video"] {
        let raw = format!("rtp://127.0.0.1:5004{tail}#sdp={encoded}");
        let Ok(spec) = SourceSpec::parse(&raw) else { continue };
        if let Ok(plan) = RtpPlan::parse(&spec, 4096) {
            check(&plan)?;
        }
    }
    if let Ok(text) = std::str::from_utf8(data) {
        for raw in [format!("rtp://[::1]:5004#{text}"), format!("udp+rtp://224.1.2.3:5004?{text}#video=h264")] {
            let Ok(spec) = SourceSpec::parse(&raw) else { continue };
            if let Ok(plan) = RtpPlan::parse(&spec, 4096) {
                check(&plan)?;
            }
        }
    }
    Ok(())
}

fn check(plan: &RtpPlan) -> Result<(), String> {
    if plan.tracks.is_empty() || plan.tracks.len() > MAX_TRACKS || plan.addrs.is_empty() || plan.addrs.len() > 2 {
        return Err("a plan out of its bounds".into());
    }
    let mut claimed = Vec::new();
    for track in &plan.tracks {
        if track.socket >= plan.addrs.len() || claimed.contains(&(track.socket, track.pt)) {
            return Err("two tracks on one payload type of a port".into());
        }
        claimed.push((track.socket, track.pt));
    }
    Ok(())
}

/// Any bytes as the datagrams of a stream arriving at a receiver of two tracks:
/// each datagram is a length byte, a step in time (milliseconds), a sender and
/// then its bytes.
///
/// Whatever comes, the receiver holds at most [`REORDER_PACKETS`] packets a
/// track, hands out no more packets than it accepted, and is empty once the
/// window has passed.
///
/// # Errors
///
/// The invariant that broke.
pub fn receiver(data: &[u8]) -> Result<(), String> {
    let clock = NonZeroU32::new(90_000).ok_or("clock")?;
    let mut receiver = Receiver::new(&[(0, 96, clock), (1, 97, clock)], 1000);
    let mut now = Instant::now();
    let mut delivered = 0_u64;
    let mut rest = data;
    while let [length, step, who, tail @ ..] = rest {
        let (datagram, after) = tail.split_at(usize::from(*length).min(tail.len()));
        rest = after;
        now += Duration::from_millis(u64::from(*step));
        let from = SocketAddr::from(([127, 0, 0, 1], 40_000 + u16::from(*who % 3)));
        let mut deliver = |_: usize, _: &[u8]| delivered += 1;
        let _ = receiver.push(now, from, datagram, &mut deliver);
        receiver.poll(now, &mut deliver);
        if receiver.held() > REORDER_PACKETS {
            return Err("more packets held than the window allows".into());
        }
    }
    let mut deliver = |_: usize, _: &[u8]| delivered += 1;
    receiver.poll(now + Duration::from_secs(1), &mut deliver);
    if receiver.held() != 0 || receiver.deadline().is_some() {
        return Err("packets still held after the window".into());
    }
    if delivered > receiver.counts().packets {
        return Err("more packets handed out than accepted".into());
    }
    Ok(())
}
