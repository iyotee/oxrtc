//! Elementary streams made by hand for the tests of [`crate::TsSource`]: an H.264
//! stream whose headers the slice reader really reads (a parameter set pair, IDR
//! and P slices that differ by `frame_num`), and a transport stream around them.
#![allow(dead_code)]

use crate::testgen::{Gen, bytes, pat, pes, pmt};

/// Bits, most significant first.
#[derive(Default)]
pub(crate) struct Bits {
    bits: Vec<bool>,
}

impl Bits {
    pub(crate) fn put(&mut self, value: u32, n: u32) -> &mut Self {
        for i in (0..n).rev() {
            self.bits.push(value >> i & 1 == 1);
        }
        self
    }

    pub(crate) fn ue(&mut self, value: u32) -> &mut Self {
        let v = value + 1;
        let len = 32 - v.leading_zeros();
        self.put(0, len - 1).put(v, len)
    }

    /// The bits and zeros to the byte (a syntax that ends its own way).
    pub(crate) fn align(&mut self) -> Vec<u8> {
        while !self.bits.len().is_multiple_of(8) {
            self.bits.push(false);
        }
        self.bits.chunks(8).map(|c| c.iter().fold(0u8, |a, b| (a << 1) | u8::from(*b))).collect()
    }

    /// The bits, a stop bit and zeros to the byte.
    pub(crate) fn finish(&mut self) -> Vec<u8> {
        self.bits.push(true);
        while !self.bits.len().is_multiple_of(8) {
            self.bits.push(false);
        }
        self.bits.chunks(8).map(|c| c.iter().fold(0u8, |a, b| (a << 1) | u8::from(*b))).collect()
    }
}

/// A baseline SPS, 320x240, `log2_max_frame_num` 4, picture order count type 2.
pub(crate) fn sps() -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(0).ue(0).ue(2).ue(1).put(0, 1).ue(19).ue(14).put(1, 1).put(1, 1).put(0, 1).put(0, 1);
    let mut nal = vec![0x67, 66, 0xC0, 30];
    nal.extend(b.finish());
    nal
}

pub(crate) fn pps() -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(0).ue(0).put(0, 1).put(0, 1).ue(0);
    let mut nal = vec![0x68];
    nal.extend(b.finish());
    nal
}

/// An IDR slice of picture `frame_num`, `size` bytes of data after its header.
pub(crate) fn idr(frame_num: u32, size: usize) -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(0).ue(7).ue(0).put(frame_num, 4).ue(0);
    let mut nal = vec![0x65];
    nal.extend(b.finish());
    nal.extend((0..size).map(|i| (i % 250) as u8 + 1));
    nal
}

/// A P slice at macroblock `first_mb` of picture `frame_num`.
pub(crate) fn p_slice(first_mb: u32, frame_num: u32, size: usize) -> Vec<u8> {
    let mut b = Bits::default();
    b.ue(first_mb).ue(5).ue(0).put(frame_num, 4);
    let mut nal = vec![0x41];
    nal.extend(b.finish());
    nal.extend((0..size).map(|i| (i % 250) as u8 + 1));
    nal
}

pub(crate) fn aud() -> Vec<u8> {
    vec![0x09, 0xF0]
}

/// NAL units behind four-byte start codes.
pub(crate) fn annex_b(nals: &[&[u8]]) -> Vec<u8> {
    nals.iter().flat_map(|n| [&[0u8, 0, 0, 1][..], n].concat()).collect()
}

/// A transport stream being written: its tables, then PES as the test says.
pub(crate) struct Ts {
    pub(crate) g: Gen,
    pub(crate) packets: Vec<Vec<u8>>,
}

pub(crate) const V: u16 = 0x100;
pub(crate) const A: u16 = 0x101;

impl Ts {
    /// A program with `streams` (type, PID, descriptors), the first one the clock.
    pub(crate) fn new(streams: &[(u8, u16, &[u8])]) -> Self {
        let mut g = Gen::default();
        let mut packets = g.section(0, &pat(&[(1, 0x1000)], 0));
        let clock = streams.first().map_or(V, |s| s.1);
        packets.extend(g.section(0x1000, &pmt(1, 0, clock, streams)));
        Self { g, packets }
    }

    /// A PES of `stream_id` on `pid`.
    pub(crate) fn pes(&mut self, pid: u16, stream_id: u8, pts: Option<u64>, dts: Option<u64>, payload: &[u8]) {
        let packets = self.g.pes(pid, &pes(stream_id, pts, dts, payload, false), None, false);
        self.packets.extend(packets);
    }

    /// The same program's tables again (a PMT repeated, or another version).
    pub(crate) fn tables(&mut self, version: u8, streams: &[(u8, u16, &[u8])]) {
        let clock = streams.first().map_or(V, |s| s.1);
        let sec = pmt(1, version, clock, streams);
        let packets = self.g.section(0x1000, &sec);
        self.packets.extend(packets);
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        bytes(&self.packets)
    }
}
