//! The ingest harness: the packets of a publisher over UDP, any number, any
//! order, any gaps, through the reorder buffer, the reception counters of its
//! receiver report and the depacketizer, as the connection runs them.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use bytes::Bytes;
use oxrtc_core::Codec;
use oxrtc_depacketize::{DepacketizerSpec, Reception, Reorder, TrackDepacketizer};

/// Packets one run reads at most.
const MAX_PACKETS: usize = 2000;

fn packet(seq: u16, ts: u32, payload: &[u8]) -> Bytes {
    let mut p = vec![0x80, 8];
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ts.to_be_bytes());
    p.extend_from_slice(&1u32.to_be_bytes());
    p.extend_from_slice(payload);
    Bytes::from(p)
}

/// Any bytes as a publisher's UDP stream: the first byte is the reorder
/// buffer's bound (0 to 32), the second its window in ten-millisecond steps,
/// then records of a length, two bytes of sequence number, a step in time
/// and a payload. Never a panic; the buffer holds its bound; every packet is
/// counted exactly once (let out, held, late, repeated or a stray); what comes
/// out is in sequence between restarts; the counters of the receiver report
/// stay inside the fields they are written to.
pub fn rtp_ingest(data: &[u8]) -> Result<(), String> {
    let Some((&bound, rest)) = data.split_first() else { return Ok(()) };
    let Some((&window, mut rest)) = rest.split_first() else { return Ok(()) };
    let bound = usize::from(bound % 33);
    let mut buffer = Reorder::new(bound, Duration::from_millis(u64::from(window) * 10));
    let t0 = Instant::now();
    let mut reception = Reception::new(NonZeroU32::new(8000).ok_or("")?, t0);
    let spec = DepacketizerSpec {
        media: "audio".to_owned(),
        encoding: "pcma".to_owned(),
        clock_rate: NonZeroU32::new(8000).ok_or("")?,
        channels: None,
        fmtp: None,
    };
    let mut depacketizer = TrackDepacketizer::new(spec, Codec::Pcma, 4096)?;
    let (mut now, mut pushed, mut released, mut frames) = (t0, 0u64, 0u64, 0u64);
    let mut last: Option<u16> = None;
    let mut restarts = 0u64;
    let (mut ts, mut out, mut scratch) = (0u32, Vec::new(), Vec::new());
    while pushed < MAX_PACKETS as u64 {
        let Some((&length, tail)) = rest.split_first() else { break };
        let take = usize::from(length).min(tail.len());
        let (record, after) = tail.split_at(take);
        rest = after;
        let (seq, step, payload) = match record {
            [a, b, step, payload @ ..] => (u16::from_be_bytes([*a, *b]), *step, payload),
            _ => (pushed as u16, 0, record),
        };
        now += Duration::from_millis(u64::from(step));
        ts = ts.wrapping_add(160);
        pushed += 1;
        reception.packet(seq, ts, now);
        out.clear();
        buffer.push(seq, packet(seq, ts, payload), now, &mut out);
        buffer.flush_due(now, &mut out);
        if buffer.held() > bound {
            return Err(format!("{} packets held, the bound is {bound}", buffer.held()));
        }
        let stats = buffer.stats();
        let restarted = stats.restarts != restarts;
        restarts = stats.restarts;
        for released_packet in &out {
            let head: [u8; 2] = released_packet
                .get(2..4)
                .and_then(|head| head.try_into().ok())
                .ok_or("a packet without a sequence number")?;
            let seq = u16::from_be_bytes(head);
            if let Some(previous) = last
                && !restarted
            {
                // Ahead of the one due, not of the last one: with half the counter's range each way, the
                // packet 0x8000 after the last is still the furthest one ahead that the buffer lets out.
                if seq.wrapping_sub(previous.wrapping_add(1)) >= 0x8000 {
                    return Err(format!("sequence {previous} then {seq} came out of the buffer"));
                }
            }
            last = Some(seq);
            released += 1;
            scratch.clear();
            let _ = depacketizer.push(released_packet, &mut scratch);
            frames += scratch.len() as u64;
        }
        let accounted = released + buffer.held() as u64 + stats.late + stats.duplicate + stats.strays;
        if accounted != pushed {
            return Err(format!("{pushed} packets in, {accounted} accounted for ({stats:?}, {} held)", buffer.held()));
        }
    }
    out.clear();
    buffer.flush(&mut out);
    if buffer.held() != 0 || buffer.deadline().is_some() {
        return Err("a flushed buffer still holds packets".to_owned());
    }
    if frames > released {
        return Err(format!("{frames} frames from {released} packets"));
    }
    let block = reception.block(now);
    if !(-0x80_0000..=0x7f_ffff).contains(&block.cumulative_lost) {
        return Err(format!("cumulative loss {} does not fit 24 bits", block.cumulative_lost));
    }
    Ok(())
}
