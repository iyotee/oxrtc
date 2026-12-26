//! Transport streams made by hand, packet by packet, for the demuxer's tests
//! and fuzz harness: tables with any version, programs and descriptors, PES
//! with or without a declared length, and the damage a test wants done to
//! them (a packet dropped, repeated, a byte lost) done on the packets.

use std::collections::BTreeMap;

use crate::PACKET_SIZE;
use crate::crc::crc32;
use crate::packet::{Marks, Pid};

/// A long section: header, `body`, CRC.
pub fn long_section(table_id: u8, extension: u16, version: u8, current: bool, body: &[u8]) -> Vec<u8> {
    let length = 5 + body.len() + 4;
    let mut out = vec![table_id, 0xB0 | ((length >> 8) & 0x0F) as u8, length as u8];
    out.extend_from_slice(&extension.to_be_bytes());
    out.push(0xC0 | ((version & 0x1F) << 1) | u8::from(current));
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(body);
    let crc = crc32(&out);
    out.extend_from_slice(&crc.to_be_bytes());
    out
}

fn pid_field(pid: u16) -> [u8; 2] {
    [0xE0 | ((pid >> 8) & 0x1F) as u8, pid as u8]
}

/// A PAT: (program number, PID) pairs, program 0 being the network's.
pub fn pat(programs: &[(u16, u16)], version: u8) -> Vec<u8> {
    let mut body = Vec::new();
    for (number, pid) in programs {
        body.extend_from_slice(&number.to_be_bytes());
        body.extend_from_slice(&pid_field(*pid));
    }
    long_section(0, 1, version, true, &body)
}

/// A stream of a PMT: type, PID, descriptors.
pub type Entry<'a> = (u8, u16, &'a [u8]);

/// A PMT body (its section is [`pmt`]).
pub fn pmt_body(pcr_pid: u16, streams: &[Entry<'_>]) -> Vec<u8> {
    let mut body = pid_field(pcr_pid).to_vec();
    body.extend_from_slice(&[0xF0, 0x00]);
    for (stream_type, pid, descriptors) in streams {
        body.push(*stream_type);
        body.extend_from_slice(&pid_field(*pid));
        body.extend_from_slice(&[0xF0 | ((descriptors.len() >> 8) & 3) as u8, descriptors.len() as u8]);
        body.extend_from_slice(descriptors);
    }
    body
}

/// A PMT.
pub fn pmt(program: u16, version: u8, pcr_pid: u16, streams: &[Entry<'_>]) -> Vec<u8> {
    long_section(2, program, version, true, &pmt_body(pcr_pid, streams))
}

fn stamp(prefix: u8, t: u64) -> [u8; 5] {
    [
        (prefix << 4) | ((((t >> 30) & 7) as u8) << 1) | 1,
        (t >> 22) as u8,
        (((t >> 14) & 0xFE) as u8) | 1,
        (t >> 7) as u8,
        (((t << 1) & 0xFE) as u8) | 1,
    ]
}

/// A PES: its header with the times given, the length it declares (or 0),
/// then `payload`.
pub fn pes(stream_id: u8, pts: Option<u64>, dts: Option<u64>, payload: &[u8], declared: bool) -> Vec<u8> {
    let mut fields = Vec::new();
    let flags = match (pts, dts) {
        (Some(p), Some(d)) => {
            fields.extend_from_slice(&stamp(3, p));
            fields.extend_from_slice(&stamp(1, d));
            0xC0
        }
        (Some(p), None) => {
            fields.extend_from_slice(&stamp(2, p));
            0x80
        }
        _ => 0,
    };
    let after = 3 + fields.len() + payload.len();
    let length = if declared { u16::try_from(after).unwrap_or(0) } else { 0 };
    let mut out = vec![0, 0, 1, stream_id];
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(&[0x80, flags, fields.len() as u8]);
    out.extend_from_slice(&fields);
    out.extend_from_slice(payload);
    out
}

/// Packets from the tables and PES given, with the continuity counters of
/// each PID kept.
#[derive(Debug, Default)]
pub struct Gen {
    pes: BTreeMap<u16, Pid>,
    tables: BTreeMap<u16, u8>,
}

fn split(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes.chunks(PACKET_SIZE).map(<[u8]>::to_vec).collect()
}

impl Gen {
    /// A section as packets: the pointer field, the continuation, `0xFF` after it.
    pub fn section(&mut self, pid: u16, section: &[u8]) -> Vec<Vec<u8>> {
        let mut data = vec![0];
        data.extend_from_slice(section);
        let mut out = Vec::new();
        for (i, piece) in data.chunks(PACKET_SIZE - 4).enumerate() {
            let counter = self.tables.entry(pid).or_insert(0);
            let mut p = vec![0x47, (u8::from(i == 0) << 6) | ((pid >> 8) & 0x1F) as u8, pid as u8, 0x10 | *counter];
            *counter = (*counter + 1) & 0x0F;
            p.extend_from_slice(piece);
            p.resize(PACKET_SIZE, 0xFF);
            out.push(p);
        }
        out
    }

    /// A whole PES as packets, the PCR (27 MHz, a multiple of 300) and the random access flag in the first.
    pub fn pes(&mut self, pid: u16, bytes: &[u8], pcr: Option<u64>, random_access: bool) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let marks = Marks { pcr: pcr.map(|p| p / 300), random_access, discontinuity: false };
        self.pes.entry(pid).or_insert_with(|| Pid::new(pid)).pes(&mut out, bytes, marks);
        split(&out)
    }
}

/// A null packet.
pub fn null_packet() -> Vec<u8> {
    let mut p = vec![0x47, 0x1F, 0xFF, 0x10];
    p.resize(PACKET_SIZE, 0xFF);
    p
}

/// `packets` at a stride: 192 puts a four-byte extra header before each, 204
/// sixteen bytes of parity after.
pub fn strided(packets: &[Vec<u8>], stride: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, p) in packets.iter().enumerate() {
        if stride == 192 {
            out.extend_from_slice(&(i as u32).to_be_bytes());
        }
        out.extend_from_slice(p);
        if stride == 204 {
            out.extend_from_slice(&[0xAA; 16]);
        }
    }
    out
}

/// `packets` as one stream of bytes.
pub fn bytes(packets: &[Vec<u8>]) -> Vec<u8> {
    packets.concat()
}
