//! The demuxer's harness: any bytes, and streams built from any bytes with
//! packets lost, repeated and flagged, read whole and in pieces.

use crate::testgen::{Gen, bytes, null_packet, pat, pes, pmt, strided};
use crate::{DemuxEvent, Demuxer, Limits, PACKET_SIZE};

const V: u16 = 0x100;
const A: u16 = 0x101;

/// Bounds small enough for a short input to reach them.
pub(super) fn tight() -> Limits {
    Limits {
        max_pes_bytes: 2048,
        max_pids: 4,
        max_programs: 4,
        max_section_bytes: 512,
        max_held_bytes: 16 * 1024,
        max_scrambled_run: 4,
    }
}

/// `data` read in pieces of `chunk` bytes; each piece's held bytes are checked.
fn read(data: &[u8], chunk: usize, limits: &Limits) -> Result<Vec<DemuxEvent>, String> {
    let mut d = Demuxer::with_limits(limits.clone());
    let mut events = Vec::new();
    for piece in data.chunks(chunk.max(1)) {
        d.push(piece, &mut events);
        if d.held_bytes() > d.limits().max_held_bytes {
            return Err(format!("{} bytes held, the bound is {}", d.held_bytes(), d.limits().max_held_bytes));
        }
    }
    d.finish(&mut events);
    if d.held_bytes() != 0 {
        return Err(format!("{} bytes held after the end", d.held_bytes()));
    }
    Ok(events)
}

fn same(a: &[DemuxEvent], b: &[DemuxEvent], what: &str) -> Result<(), String> {
    if a == b {
        return Ok(());
    }
    let at = a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
    Err(format!("{what}: {} events against {}, the first difference at {at}", a.len(), b.len()))
}

fn payload_of(events: &[DemuxEvent]) -> usize {
    events.iter().map(|e| if let DemuxEvent::Pes(p) = e { p.data.len() } else { 0 }).sum()
}

/// One input read whole and in pieces: the same events, within the bounds,
/// never more payload than input, no PES over its bound.
fn check_input(input: &[u8], chunk: usize, limits: &Limits) -> Result<Vec<DemuxEvent>, String> {
    let whole = read(input, input.len(), limits)?;
    let pieces = read(input, chunk, limits)?;
    same(&whole, &pieces, "the pieces")?;
    let total = payload_of(&whole);
    if total > input.len() {
        return Err(format!("{total} bytes of PES read from {} bytes", input.len()));
    }
    for e in &whole {
        if let DemuxEvent::Pes(p) = e
            && p.data.len() > limits.max_pes_bytes.max(16)
        {
            return Err(format!("a PES of {} bytes over the bound", p.data.len()));
        }
    }
    Ok(whole)
}

fn tables(g: &mut Gen) -> Vec<Vec<u8>> {
    let mut out = g.section(0, &pat(&[(1, 0x1000)], 0));
    out.extend(g.section(0x1000, &pmt(1, 0, V, &[(0x1B, V, &[]), (0x0F, A, &[])])));
    out
}

/// What each damage does to the packets of one PES.
pub(super) fn damage(kind: u8, at: usize, packets: &mut Vec<Vec<u8>>) -> bool {
    let n = packets.len();
    if n == 0 {
        return false;
    }
    let i = at % n;
    match kind {
        1 => {
            packets.remove(i);
        }
        2 => {
            let copy = packets.get(i).cloned().unwrap_or_default();
            packets.insert(i, copy);
        }
        3 => {
            if let Some(b) = packets.get_mut(i).and_then(|p| p.get_mut(1)) {
                *b |= 0x80;
            }
        }
        4 => packets.insert(i, null_packet()),
        5 => {
            if i + 1 >= n {
                return false;
            }
            packets.swap(i, i + 1);
        }
        6 => {
            packets.remove(i);
            if i < packets.len() {
                packets.remove(i);
            }
        }
        7 => {
            // One byte lost inside a packet: the alignment shifts from there on.
            let Some(p) = packets.get_mut(i) else { return false };
            let at = (at.wrapping_mul(37) + 1) % p.len().max(1);
            p.remove(at);
        }
        _ => return false,
    }
    // A repeated once and a null packet lose nothing.
    !matches!(kind, 2 | 4)
}

/// A stream written from the input, damaged: every PES the demuxer gives is
/// one that was written, whole, the ones of a PID in the order written, and
/// an undamaged stream gives every one.
fn built(data: &[u8]) -> Result<(), String> {
    let Some((&config, mut rest)) = data.split_first() else { return Ok(()) };
    let stride = [188, 192, 204].get(usize::from(config % 3)).copied().unwrap_or(188);
    let chunk = 1 + usize::from(config >> 2) * 5;
    let mut g = Gen::default();
    let mut packets = tables(&mut g);
    let mut want: Vec<(u16, Vec<u8>)> = Vec::new();
    let mut damaged = false;
    while let [op, len, tail @ ..] = rest {
        let (body, after) = tail.split_at(usize::from(*len % 64).saturating_mul(8).min(tail.len()));
        rest = after;
        // A payload that carries a sync byte at the right places can pass for
        // packets after a byte was lost (three sync bytes in a row at the
        // stride are believed again: 2^-16 for bytes that are not ones'
        // own); the damage here is judged on streams without that chance.
        let body: Vec<u8> = body.iter().map(|b| if *b == 0x47 { 0x46 } else { *b }).collect();
        let body = body.as_slice();
        let (pid, id) = if op & 1 == 0 { (V, 0xE0) } else { (A, 0xC0) };
        let time = u64::from(*len) * 3600;
        let mut made = g.pes(pid, &pes(id, Some(time), None, body, op & 2 != 0), None, false);
        want.push((pid, body.to_vec()));
        damaged |= damage((op >> 2) & 7, usize::from(op >> 5) + usize::from(*len), &mut made);
        packets.extend(made);
        if op & 0x80 != 0 && packets.len().is_multiple_of(7) {
            packets.extend(tables(&mut g));
        }
    }
    // A last PES on each PID closes the one before it, whichever way it ended.
    for (pid, id) in [(V, 0xE0), (A, 0xC0)] {
        packets.extend(g.pes(pid, &pes(id, Some(1), None, b"end", true), None, false));
        want.push((pid, b"end".to_vec()));
    }
    let events = check_input(&strided(&packets, stride), chunk, &Limits::default())?;
    let (mut next_v, mut next_a) = (0usize, 0usize);
    for e in &events {
        let DemuxEvent::Pes(p) = e else { continue };
        let next = if p.pid == A { &mut next_a } else { &mut next_v };
        let skip = want
            .iter()
            .skip(*next)
            .position(|(pid, body)| *pid == p.pid && body.as_slice() == p.data.as_ref())
            .ok_or_else(|| {
                format!("a PES of {} bytes on {:#x} that was not written whole, in order", p.data.len(), p.pid)
            })?;
        *next += skip + 1;
    }
    let given = events.iter().filter(|e| matches!(e, DemuxEvent::Pes(_))).count();
    if !damaged && given != want.len() {
        return Err(format!("{given} PES read of {} written, nothing damaged", want.len()));
    }
    Ok(())
}

/// Any bytes into the demuxer: as they are, and with each packet's first byte
/// made a sync byte behind real tables; read whole and in pieces with small
/// bounds, the same events, the bytes held within the bound, no more payload
/// than input; and a stream written from the input with packets lost,
/// repeated, swapped, flagged and padded and a byte lost inside a packet,
/// which gives only PES that were written
/// whole.
pub fn demux_bytes(data: &[u8]) -> Result<(), String> {
    let chunk = 1 + usize::from(data.first().copied().unwrap_or(0)) * 3;
    let limits = tight();
    check_input(data, chunk, &limits)?;
    let whole = data.len() - data.len() % PACKET_SIZE;
    let mut synced = data.get(..whole).unwrap_or_default().to_vec();
    for packet in synced.chunks_mut(PACKET_SIZE) {
        if let Some(first) = packet.first_mut() {
            *first = 0x47;
        }
    }
    let mut g = Gen::default();
    let mut stream = bytes(&tables(&mut g));
    stream.extend_from_slice(&bytes(&tables(&mut g)));
    stream.extend_from_slice(&synced);
    check_input(&stream, chunk, &limits)?;
    built(data)
}
