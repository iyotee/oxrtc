//! A bit writer for H.264 syntax: fixed-length fields, Exp-Golomb codes, the
//! RBSP trailing bits and the emulation prevention of a NAL unit
//! (ITU-T H.264, 7.2, 7.3.2.11 and 9.1).

/// Writes bits most significant first into a growing buffer.
#[derive(Debug, Default, Clone)]
pub struct BitWriter {
    bytes: Vec<u8>,
    /// Bits of the byte being filled, left-aligned.
    partial: u8,
    /// How many bits of `partial` are used (0 to 7).
    used: u32,
}

impl BitWriter {
    /// An empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// A writer with room for `bytes` bytes.
    pub fn with_capacity(bytes: usize) -> Self {
        Self { bytes: Vec::with_capacity(bytes), partial: 0, used: 0 }
    }

    /// One bit.
    pub fn bit(&mut self, value: bool) {
        self.partial |= u8::from(value) << (7 - self.used);
        self.used += 1;
        if self.used == 8 {
            self.bytes.push(self.partial);
            self.partial = 0;
            self.used = 0;
        }
    }

    /// The low `count` bits of `value` (at most 32), most significant first.
    pub fn bits(&mut self, value: u32, count: u32) {
        if self.used == 0 && count == 8 {
            self.bytes.push(u8::try_from(value & 0xFF).unwrap_or(0));
            return;
        }
        for shift in (0..count.min(32)).rev() {
            self.bit(value >> shift & 1 == 1);
        }
    }

    /// An unsigned Exp-Golomb code, `ue(v)`: `value + 1` in binary, preceded
    /// by as many zeros as it has bits after the first.
    pub fn ue(&mut self, value: u32) {
        let code = u64::from(value) + 1;
        let length = 64 - code.leading_zeros();
        for _ in 1..length {
            self.bit(false);
        }
        for shift in (0..length).rev() {
            self.bit(code >> shift & 1 == 1);
        }
    }

    /// A signed Exp-Golomb code, `se(v)`: 1, -1, 2, -2... map to 1, 2, 3, 4...
    pub fn se(&mut self, value: i32) {
        let code = if value > 0 { value.unsigned_abs() * 2 - 1 } else { value.unsigned_abs() * 2 };
        self.ue(code);
    }

    /// Whether the writer stands on a byte boundary.
    pub fn is_aligned(&self) -> bool {
        self.used == 0
    }

    /// Zero bits up to the next byte boundary (`pcm_alignment_zero_bit`).
    pub fn align_zero(&mut self) {
        while !self.is_aligned() {
            self.bit(false);
        }
    }

    /// Whole bytes at a byte boundary (the samples of an `I_PCM` macroblock).
    /// Off a boundary the bytes are written bit by bit, so nothing is lost.
    pub fn bytes(&mut self, data: &[u8]) {
        if self.is_aligned() {
            self.bytes.extend_from_slice(data);
        } else {
            for &byte in data {
                self.bits(u32::from(byte), 8);
            }
        }
    }

    /// The bits written so far.
    pub fn bit_len(&self) -> usize {
        self.bytes.len() * 8 + self.used as usize
    }

    /// Ends the RBSP: the stop bit, then zeros up to a byte boundary.
    pub fn finish(mut self) -> Vec<u8> {
        self.bit(true);
        self.align_zero();
        self.bytes
    }
}

/// A NAL unit: its header byte, then the payload with every `00 00 0x`
/// (x up to 3) broken by an emulation prevention byte `03`. No start code and
/// no length: the caller frames it.
pub fn nal_unit(ref_idc: u8, nal_type: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rbsp.len() + rbsp.len() / 64 + 2);
    out.push((ref_idc & 3) << 5 | (nal_type & 0x1f));
    let mut zeros = 0usize;
    for &byte in rbsp {
        if zeros >= 2 && byte <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxrtc_core::bits::{BitReader, rbsp};

    #[test]
    fn exp_golomb_codes_are_the_standards() {
        let mut w = BitWriter::new();
        for v in 0..5 {
            w.ue(v);
        }
        // 1, 010, 011, 00100, 00101 then the stop bit and padding.
        assert_eq!(w.finish(), vec![0b1010_0110, 0b0100_0010, 0b1100_0000]);
    }

    #[test]
    fn signed_codes_map_in_the_standards_order() {
        let mut w = BitWriter::new();
        for v in [0, 1, -1, 2, -2] {
            w.se(v);
        }
        let data = w.finish();
        let mut r = BitReader::new(&data);
        for expected in [0, 1, -1, 2, -2] {
            assert_eq!(r.se(), Ok(expected));
        }
    }

    #[test]
    fn every_code_reads_back_through_the_core_reader() {
        let mut w = BitWriter::new();
        let values = [0u32, 1, 2, 7, 8, 255, 256, 65_535, 1 << 20, u32::MAX - 1];
        for v in values {
            w.ue(v);
        }
        w.bits(0b101, 3);
        let data = w.finish();
        let mut r = BitReader::new(&data);
        for v in values {
            assert_eq!(r.ue(), Ok(v));
        }
        assert_eq!(r.bits(3), Ok(0b101));
    }

    #[test]
    fn the_stop_bit_follows_the_last_bit_and_padding_is_zero() {
        let mut w = BitWriter::new();
        w.bits(0b11, 2);
        assert_eq!(w.finish(), vec![0b1110_0000]);
        let mut aligned = BitWriter::new();
        aligned.bits(0xAB, 8);
        assert_eq!(aligned.finish(), vec![0xAB, 0x80]);
    }

    #[test]
    fn emulation_prevention_round_trips() {
        for payload in [
            vec![0, 0, 0, 0, 0],
            vec![0, 0, 1],
            vec![0, 0, 2, 0, 0, 3],
            vec![1, 0, 0, 4, 0, 0, 0],
            vec![0, 0, 3, 0, 0, 0, 1],
        ] {
            let nal = nal_unit(3, 5, &payload);
            assert_eq!(nal.first(), Some(&0x65));
            assert!(!nal.windows(3).any(|w| w[0] == 0 && w[1] == 0 && w[2] <= 2), "{nal:?}");
            assert_eq!(rbsp(nal.get(1..).unwrap_or_default()), payload);
        }
    }

    #[test]
    fn bytes_off_a_boundary_are_written_bit_by_bit() {
        let mut w = BitWriter::new();
        w.bit(true);
        w.bytes(&[0xFF]);
        assert_eq!(w.bit_len(), 9);
        assert_eq!(w.finish(), vec![0xFF, 0xC0]);
    }
}
