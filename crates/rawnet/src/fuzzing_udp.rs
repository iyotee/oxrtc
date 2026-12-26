//! Harness of the fuzz target `udp_source` (`fuzz/`) and its property twin
//! (`fuzzing_tests.rs`): datagrams of a listening MPEG-TS source, whole through
//! the sender lock, the queue's bound and the transport-stream reader.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use oxrtc_core::{Codec, Frame, TrackInfo};
use oxrtc_mpegts::{MuxOptions, StreamMux};
use oxrtc_rawfmt::{Format, RawReader, Unit};

use crate::queue::queue;
use crate::sender::{Admit, SenderLock};
use crate::ts_reader::{TsReader, TsStats};

/// What the reader may hold between two datagrams, whatever it is sent: its
/// demuxer's and probe's bounds (64 MiB and 5 MiB) and a margin.
const HELD_BOUND: usize = 80 * 1024 * 1024;

fn reader() -> TsReader {
    TsReader::new("fuzz".into(), None, 1000, 0, Arc::new(TsStats::default()))
}

/// A transport stream of `frames` Opus packets of 20 ms.
fn stream(frames: usize, noise: u8) -> Vec<u8> {
    let tracks = [TrackInfo::audio(Codec::Opus, 48_000, 2)];
    let Ok(mut mux) = StreamMux::new(&tracks, MuxOptions { muxdelay_ms: 0, ..MuxOptions::default() }) else {
        return Vec::new();
    };
    let mut out = mux.tables().to_vec();
    for n in 0..frames {
        let mut packet = vec![0xF8, 0xFF, 0xFE];
        packet.extend((0..40).map(|i| u8::try_from((n + i) % 251).unwrap_or(0) ^ noise));
        let frame = Frame::new(0, i64::try_from(n).unwrap_or(0) * 960, true, Bytes::from(packet));
        if let Ok(bytes) = mux.push(0, &frame) {
            out.extend_from_slice(&bytes);
        }
    }
    out
}

fn frames_of(units: &[Unit]) -> Vec<(u8, i64, Bytes)> {
    units
        .iter()
        .filter_map(|u| match u {
            Unit::Frame(f) => Some((f.track, f.pts, f.data.clone())),
            _ => None,
        })
        .collect()
}

/// Any bytes as the datagrams of a stream: each is a length (in 16 bytes), a
/// way it is mishandled on the way (kept, sent twice, cut short, swapped with
/// the next, dropped) and a sender, then that many bytes of the input.
///
/// Whatever comes, the reader holds a bounded amount, the queue never holds
/// more than its bound, a datagram of another sender is never read while the
/// first one talks, and no panic.
///
/// Then a real stream cut at the places the input says (the first datagram
/// whole packets, the rest anywhere) gives the same frames as the same bytes
/// read as one stream.
///
/// # Errors
///
/// The invariant that broke.
pub fn udp_source(data: &[u8]) -> Result<(), String> {
    hostile(data)?;
    cut(data)
}

fn hostile(data: &[u8]) -> Result<(), String> {
    let mut lock = SenderLock::new(Format::MpegTs { stride: 188 }, 10_000);
    let mut reader = reader();
    let (producer, _consumer) = queue(64 * 1024);
    let mut now = Instant::now();
    let mut held_back: Option<(SocketAddr, Vec<u8>)> = None;
    let mut rest = data;
    let mut units = Vec::new();
    while let [length, how, who, tail @ ..] = rest {
        let (datagram, after) = tail.split_at((usize::from(*length) * 16).min(tail.len()));
        rest = after;
        now += Duration::from_millis(u64::from(*how >> 4) * 40);
        let from = SocketAddr::from(([127, 0, 0, 1], 40_000 + u16::from(*who % 3)));
        let mut sent = vec![(from, datagram.to_vec())];
        match *how & 7 {
            1 => sent.push((from, datagram.to_vec())),
            2 => {
                if let Some(first) = sent.first_mut() {
                    first.1.truncate(datagram.len() / 2);
                }
            }
            3 => held_back = held_back.take().or(sent.pop()),
            4 => sent.clear(),
            _ => {}
        }
        if *how & 7 != 3 {
            sent.extend(held_back.take());
        }
        for (from, bytes) in sent {
            if bytes.is_empty() {
                continue;
            }
            if lock.admit(now, from, &bytes) == Admit::Take {
                if lock.sender() != Some(from) {
                    return Err("a datagram taken from a sender that does not hold the lock".into());
                }
                let _ = producer.push(&bytes);
                if producer.queued() > 64 * 1024 {
                    return Err("the queue holds more than its bound".into());
                }
                units.clear();
                let _ = reader.push(&bytes, &mut units);
                if reader.held() > HELD_BOUND {
                    return Err("the reader holds more than its bound".into());
                }
            }
        }
    }
    Ok(())
}

fn cut(data: &[u8]) -> Result<(), String> {
    let frames = 20 + usize::from(data.first().copied().unwrap_or(0) % 60);
    let bytes = stream(frames, data.get(1).copied().unwrap_or(0) & 1);
    if bytes.is_empty() {
        return Ok(());
    }
    let mut whole = reader();
    let mut a = Vec::new();
    whole.push(&bytes, &mut a).map_err(|e| format!("refused a stream it made: {e}"))?;
    whole.finish(&mut a);

    let mut lock = SenderLock::new(Format::MpegTs { stride: 188 }, u32::MAX);
    let mut pieces = reader();
    let mut b = Vec::new();
    let from = SocketAddr::from(([127, 0, 0, 1], 40_000));
    let first = 188 * (1 + usize::from(data.get(2).copied().unwrap_or(0) % 7));
    let mut at = first.min(bytes.len());
    let mut sizes = data.iter().skip(3).map(|n| usize::from(*n) * 5);
    let mut starts = vec![(0, at)];
    while at < bytes.len() {
        let size = sizes.next().unwrap_or(1316).max(1).min(bytes.len() - at);
        starts.push((at, at + size));
        at += size;
    }
    let now = Instant::now();
    for (from_byte, to_byte) in starts {
        let piece = bytes.get(from_byte..to_byte).unwrap_or_default();
        if lock.admit(now, from, piece) != Admit::Take {
            return Err("a datagram of the only sender was turned away".into());
        }
        pieces.push(piece, &mut b).map_err(|e| format!("refused a stream it made: {e}"))?;
    }
    pieces.finish(&mut b);
    if frames_of(&a) != frames_of(&b) {
        return Err(format!("{} frames whole, {} cut", frames_of(&a).len(), frames_of(&b).len()));
    }
    Ok(())
}
