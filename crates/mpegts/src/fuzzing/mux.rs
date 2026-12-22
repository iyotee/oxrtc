//! The streaming writer's harness: tracks and frames made from any bytes
//! (options, gaps of every size, restarts, refused frames) through a
//! [`StreamMux`], read back by the independent reader. The invariants: whole
//! packets, counters unbroken across the tables, the clock references and the
//! null packets; each accepted frame one PES on its track at its time with its
//! bytes at the end; the clock never back and never more than the period
//! apart except across a marked discontinuity; the PMT's version moving one
//! step at a time; the counters equal to what the reader counts; the
//! datagram helper cutting at packet boundaries and losing nothing; a refused
//! frame writing nothing.

use bytes::Bytes;
use oxrtc_core::{Codec, Frame, TrackInfo};

use super::{carried, tracks};
use crate::pes::TIME_MASK;
use crate::reader::read;
use crate::{CLOCK, MuxOptions, PACKET_SIZE, StreamMux, chunks};

struct Expected {
    track: usize,
    pts: u64,
    dts: u64,
    tail: Vec<u8>,
}

/// The options the input's first byte picks.
fn options(pick: u8) -> MuxOptions {
    MuxOptions {
        pat_period_ms: *[0, 10, 100, 1000].get(usize::from(pick & 3)).unwrap_or(&100),
        pcr_period_ms: *[10, 40, 100].get(usize::from((pick >> 2) % 3)).unwrap_or(&40),
        muxdelay_ms: *[0, 700, 10_000].get(usize::from((pick >> 4) % 3)).unwrap_or(&700),
        muxrate: (pick & 0x40 != 0).then_some(2_000_000),
        tables_at_keyframes: pick & 0x80 == 0,
        g711: false,
    }
}

fn to_90k(t: i64, info: &TrackInfo) -> u64 {
    u64::try_from(i128::from(t) * i128::from(CLOCK) / i128::from(info.clock_rate)).unwrap_or(0)
}

/// Tracks, options and frames from any bytes, through a [`StreamMux`], read back.
pub fn mux_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&choice, rest)) = data.split_first() else { return Ok(()) };
    let (&extra_len, rest) = rest.split_first().unwrap_or((&0, &[]));
    let (extra, mut rest) = rest.split_at(usize::from(extra_len % 16).min(rest.len()));
    let infos = tracks(choice, extra);
    let opts = options(extra.first().copied().unwrap_or(0x11));
    let Ok(mut mux) = StreamMux::new(&infos, opts) else { return Ok(()) };
    let delay = u64::from(opts.muxdelay_ms) * u64::from(CLOCK) / 1000;
    let mut out = Vec::new();
    let mut times = vec![0i64; infos.len()];
    let mut expected = Vec::new();
    while let [op, len, step, tail @ ..] = rest {
        let (payload, after) = tail.split_at(usize::from(*len).min(tail.len()));
        rest = after;
        let track = usize::from(*op) % infos.len();
        let info = infos.get(track).ok_or("no track")?;
        if op & 0x40 != 0 && op & 0x80 == 0 {
            mux.mark_discontinuity();
        }
        let frame_data = match info.codec {
            Codec::H264 | Codec::H265 if op & 0x20 == 0 => {
                Bytes::from([&u32::try_from(payload.len()).unwrap_or(0).to_be_bytes()[..], payload].concat())
            }
            _ => Bytes::copy_from_slice(payload),
        };
        // A step of 10 ticks, or of 5 000 (a gap of seconds, and now and then a jump).
        let unit = if op & 0x08 != 0 { 5_000 } else { 10 };
        let at = times.get_mut(track).ok_or("no time")?;
        *at += i64::from(*step) * unit;
        let shift = i64::from(op & 0x10 != 0) * i64::from(*step);
        // A decode time after the presentation time: refused.
        let dts = if op & 0x14 == 0x04 { *at + 1 } else { *at };
        let frame = Frame::new(track as u8, *at + shift, op & 0x80 != 0, frame_data.clone());
        let before = out.len();
        match mux.push_decoded(track, &frame, dts) {
            Ok(bytes) => {
                if bytes.len() % PACKET_SIZE != 0 {
                    return Err("bytes that are not whole packets".to_owned());
                }
                out.extend_from_slice(&bytes);
                expected.push(Expected {
                    track,
                    pts: (to_90k(*at + shift, info) + delay) & TIME_MASK,
                    dts: (to_90k(dts, info) + delay) & TIME_MASK,
                    tail: carried(info, &frame_data),
                });
            }
            Err(_) if out.len() == before => {}
            Err(_) => return Err("a refused frame wrote bytes".to_owned()),
        }
        if op & 0xC0 == 0xC0 {
            let size = usize::from(*step) * 50;
            let pieces: Vec<Bytes> =
                chunks(&Bytes::copy_from_slice(out.get(before..).unwrap_or_default()), size).collect();
            let joined: Vec<u8> = pieces.iter().flat_map(|p| p.iter().copied()).collect();
            if joined != out.get(before..).unwrap_or_default() {
                return Err("the datagrams lost or changed bytes".to_owned());
            }
            if pieces.iter().any(|p| p.len() % PACKET_SIZE != 0 || p.len() > size.max(PACKET_SIZE)) {
                return Err("a datagram that is not whole packets within its size".to_owned());
            }
        }
    }
    let stream = read(&out).map_err(|e| format!("the stream does not read back: {e}"))?;
    check_frames(&stream, &mux, &expected)?;
    check_clock(&stream, &mux, opts)?;
    let counters = mux.counters();
    if counters.packets != (out.len() / PACKET_SIZE) as u64 || counters.nulls != stream.nulls as u64 {
        return Err(format!(
            "counters {counters:?} against {} packets, {} nulls",
            out.len() / PACKET_SIZE,
            stream.nulls
        ));
    }
    Ok(())
}

fn check_frames(stream: &crate::reader::Read, mux: &StreamMux, expected: &[Expected]) -> Result<(), String> {
    for (track, pid) in mux.pids().iter().enumerate() {
        let got: Vec<_> = stream.pes.iter().filter(|p| p.pid == *pid).collect();
        let want: Vec<_> = expected.iter().filter(|e| e.track == track).collect();
        if got.len() != want.len() {
            return Err(format!("track {track}: {} PES read for {} frames", got.len(), want.len()));
        }
        for (pes, frame) in got.iter().zip(want) {
            if pes.pts != Some(frame.pts) || pes.dts.unwrap_or(frame.pts) != frame.dts {
                return Err(format!(
                    "track {track}: times {:?}/{:?}, written {}/{}",
                    pes.pts, pes.dts, frame.pts, frame.dts
                ));
            }
            if !pes.data.ends_with(&frame.tail) {
                return Err(format!("track {track}: the frame's bytes are not at the end of its PES"));
            }
        }
    }
    Ok(())
}

fn check_clock(stream: &crate::reader::Read, mux: &StreamMux, opts: MuxOptions) -> Result<(), String> {
    let period = u64::from(opts.pcr_period_ms) * u64::from(CLOCK) / 1000;
    let mut last: Option<u64> = None;
    let mut flagged = 0u64;
    for mark in &stream.pcrs {
        if mark.discontinuity {
            flagged += 1;
        } else if let Some(prev) = last {
            if mark.pcr < prev {
                return Err(format!("the clock went back: {} after {prev}", mark.pcr));
            }
            if mark.pcr - prev > period {
                return Err(format!("{} ticks between two clock references, the limit is {period}", mark.pcr - prev));
            }
        }
        last = Some(mark.pcr);
    }
    if flagged != mux.counters().discontinuities {
        return Err(format!("{flagged} discontinuities read, {} counted", mux.counters().discontinuities));
    }
    let versions: Vec<u8> = stream.table_marks.iter().filter(|t| t.pid != 0).map(|t| t.version).collect();
    if versions.windows(2).any(|w| matches!(w, [a, b] if a != b && (a + 1) & 0x1F != *b)) {
        return Err(format!("the PMT's version jumped: {versions:?}"));
    }
    Ok(())
}
