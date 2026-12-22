//! The G.726 encoder and decoder (ITU-T G.726, the ADPCM of G.721 and G.723
//! at 16, 24, 32 and 40 kbit/s): one 2, 3, 4 or 5 bit code word for each
//! sample of 8 kHz sound. Both ends run the same adaptive quantizer (a fast
//! and a slow scale factor, mixed by a speed control), the same two-pole
//! six-zero predictor, and the tone and transition detectors that open the
//! adaptation when a modem tone ends.
//!
//! The samples are the 16-bit ones of RTP (the codec works on 14 bits: two
//! bits down on the way in, two bits up on the way out).
//!
//! Two packings of the code words in bytes exist on the wire and in files:
//! [`Packing::Le`] is "G726-xx" (the first code word in the low bits of the
//! first byte, what FFmpeg's `g726le` writes) and [`Packing::Be`] is
//! "AAL2-G726-xx" (ITU-T I.366.2: the first code word in the high bits, what
//! FFmpeg's `g726` writes). Equal, bit for bit, to FFmpeg's `adpcm_g726` and
//! `adpcm_g726le` encoders and decoders at the four rates (`tests/g726.rs`).

use crate::g726_core::State;

/// The bit rate, which is the size of a code word: 2, 3, 4 or 5 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rate {
    /// 16 kbit/s, 2-bit code words.
    K16,
    /// 24 kbit/s, 3-bit code words.
    K24,
    /// 32 kbit/s, 4-bit code words (the G.721 of old).
    K32,
    /// 40 kbit/s, 5-bit code words.
    K40,
}

impl Rate {
    /// The four rates, slowest first.
    pub const ALL: [Rate; 4] = [Rate::K16, Rate::K24, Rate::K32, Rate::K40];

    /// The rate for a code word of `bits` bits (2 to 5).
    #[must_use]
    pub fn from_bits(bits: u8) -> Option<Self> {
        Some(match bits {
            2 => Self::K16,
            3 => Self::K24,
            4 => Self::K32,
            5 => Self::K40,
            _ => return None,
        })
    }

    /// The rate for a bit rate in kbit/s (16, 24, 32 or 40).
    #[must_use]
    pub fn from_kbps(kbps: u32) -> Option<Self> {
        if !kbps.is_multiple_of(8) {
            return None;
        }
        Self::from_bits(u8::try_from(kbps / 8).ok()?)
    }

    /// Bits in a code word.
    #[must_use]
    pub fn bits(self) -> u8 {
        match self {
            Self::K16 => 2,
            Self::K24 => 3,
            Self::K32 => 4,
            Self::K40 => 5,
        }
    }

    /// The bit rate in kbit/s.
    #[must_use]
    pub fn kbps(self) -> u32 {
        u32::from(self.bits()) * 8
    }
}

/// The order of the code words in the bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Packing {
    /// "G726-xx": the first code word in the low bits.
    Le,
    /// "AAL2-G726-xx": the first code word in the high bits.
    Be,
}

/// The code words of a stream in bytes, in one of the two orders.
#[derive(Debug, Clone)]
struct Bits {
    bits: u32,
    packing: Packing,
    /// The bits not yet a byte (encoder) or not yet a code word (decoder).
    held: u32,
    count: u32,
}

impl Bits {
    fn new(rate: Rate, packing: Packing) -> Self {
        Self { bits: u32::from(rate.bits()), packing, held: 0, count: 0 }
    }

    fn push(&mut self, code: u32, out: &mut Vec<u8>) {
        match self.packing {
            Packing::Le => {
                self.held |= code << self.count;
                self.count += self.bits;
                while self.count >= 8 {
                    out.push((self.held & 0xFF) as u8);
                    self.held >>= 8;
                    self.count -= 8;
                }
            }
            Packing::Be => {
                self.held = (self.held << self.bits) | code;
                self.count += self.bits;
                while self.count >= 8 {
                    out.push(((self.held >> (self.count - 8)) & 0xFF) as u8);
                    self.count -= 8;
                    self.held &= (1 << self.count) - 1;
                }
            }
        }
    }

    fn feed(&mut self, byte: u8, mut each: impl FnMut(u32)) {
        let mask = (1u32 << self.bits) - 1;
        match self.packing {
            Packing::Le => {
                self.held |= u32::from(byte) << self.count;
                self.count += 8;
                while self.count >= self.bits {
                    each(self.held & mask);
                    self.held >>= self.bits;
                    self.count -= self.bits;
                }
            }
            Packing::Be => {
                self.held = (self.held << 8) | u32::from(byte);
                self.count += 8;
                while self.count >= self.bits {
                    each((self.held >> (self.count - self.bits)) & mask);
                    self.count -= self.bits;
                    self.held &= (1 << self.count) - 1;
                }
            }
        }
    }
}

/// A G.726 encoder: 16-bit samples in, code words packed in bytes out. The
/// bytes that do not complete a code word wait for the next call.
#[derive(Debug, Clone)]
pub struct Encoder {
    state: State,
    bits: Bits,
}

impl Encoder {
    /// An encoder at the start of a stream.
    #[must_use]
    pub fn new(rate: Rate, packing: Packing) -> Self {
        Self { state: State::new(rate), bits: Bits::new(rate, packing) }
    }

    /// One sample to its code word.
    pub fn encode_sample(&mut self, sample: i16) -> u8 {
        let code = self.state.quantize(i32::from(sample) / 4 - self.state.estimate());
        self.state.advance(code);
        code as u8
    }

    /// `samples` coded and appended to `out`.
    pub fn encode(&mut self, samples: &[i16], out: &mut Vec<u8>) {
        for &sample in samples {
            let code = self.encode_sample(sample);
            self.bits.push(u32::from(code), out);
        }
    }
}

/// A G.726 decoder: bytes in, 16-bit samples out, a sample for each code
/// word. Any bytes decode (the quantizer's tables hold every code).
#[derive(Debug, Clone)]
pub struct Decoder {
    state: State,
    bits: Bits,
}

impl Decoder {
    /// A decoder at the start of a stream.
    #[must_use]
    pub fn new(rate: Rate, packing: Packing) -> Self {
        Self { state: State::new(rate), bits: Bits::new(rate, packing) }
    }

    /// One code word to its sample, before the 16-bit bound: four times the
    /// 14-bit signal, which a coder that overloads can carry beyond +-32767.
    /// (FFmpeg bounds it to +-65535 and keeps the low 16 bits, so a loud
    /// overload comes out as a click of the other sign;
    /// [`Decoder::decode_code`] saturates instead.)
    pub fn decode_code_wide(&mut self, code: u8) -> i32 {
        let code = i32::from(code) & ((1 << self.state.rate_bits()) - 1);
        self.state.advance(code) << 2
    }

    /// One code word to its sample, saturated to 16 bits.
    pub fn decode_code(&mut self, code: u8) -> i16 {
        self.decode_code_wide(code).clamp(-32768, 32767) as i16
    }

    /// `coded` decoded and appended to `out`: `8 / bits` samples a byte.
    pub fn decode(&mut self, coded: &[u8], out: &mut Vec<i16>) {
        for &byte in coded {
            let mut codes = [0u8; 8];
            let mut count = 0;
            self.bits.feed(byte, |code| {
                if let Some(slot) = codes.get_mut(count) {
                    *slot = code as u8;
                    count += 1;
                }
            });
            for &code in codes.iter().take(count) {
                out.push(self.decode_code(code));
            }
        }
    }
}

/// The code words of `bytes` in their order, whole bytes only (what a
/// packet carries: a packet is a whole number of code words, but its last
/// byte may hold padding of `8 * len % bits` bits that is not a code word).
#[must_use]
pub fn unpack(bytes: &[u8], rate: Rate, packing: Packing) -> Vec<u8> {
    let mut bits = Bits::new(rate, packing);
    let mut codes = Vec::with_capacity(bytes.len() * 8 / usize::from(rate.bits()));
    for &byte in bytes {
        bits.feed(byte, |code| codes.push(code as u8));
    }
    codes
}

/// `codes` packed in bytes; the last byte is padded with zero bits.
#[must_use]
pub fn pack(codes: &[u8], rate: Rate, packing: Packing) -> Vec<u8> {
    let mut bits = Bits::new(rate, packing);
    let mut out = Vec::with_capacity(codes.len() * usize::from(rate.bits()) / 8 + 1);
    for &code in codes {
        bits.push(u32::from(code), &mut out);
    }
    if bits.count > 0 {
        let last = match packing {
            Packing::Le => bits.held,
            Packing::Be => bits.held << (8 - bits.count),
        };
        out.push((last & 0xFF) as u8);
    }
    out
}

/// The bytes of one packing as the other's: the same code words.
#[must_use]
pub fn repack(bytes: &[u8], rate: Rate, from: Packing, to: Packing) -> Vec<u8> {
    if from == to {
        return bytes.to_vec();
    }
    pack(&unpack(bytes, rate, from), rate, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packings_are_each_others_reverse() {
        for rate in Rate::ALL {
            let codes: Vec<u8> = (0..64u32).map(|i| ((i * 7 + 3) % (1 << rate.bits())) as u8).collect();
            for packing in [Packing::Le, Packing::Be] {
                let bytes = pack(&codes, rate, packing);
                assert_eq!(bytes.len(), codes.len() * usize::from(rate.bits()) / 8);
                assert_eq!(unpack(&bytes, rate, packing), codes, "{rate:?} {packing:?}");
            }
        }
    }

    #[test]
    fn the_two_packings_differ_by_where_the_first_word_sits() {
        let codes = [1u8, 2, 3, 0];
        assert_eq!(pack(&codes, Rate::K32, Packing::Le), vec![0x21, 0x03]);
        assert_eq!(pack(&codes, Rate::K32, Packing::Be), vec![0x12, 0x30]);
        assert_eq!(repack(&[0x21, 0x03], Rate::K32, Packing::Le, Packing::Be), vec![0x12, 0x30]);
    }

    #[test]
    fn silence_stays_near_zero() {
        for rate in Rate::ALL {
            let mut encoder = Encoder::new(rate, Packing::Le);
            let mut decoder = Decoder::new(rate, Packing::Le);
            let mut coded = Vec::new();
            encoder.encode(&[0; 800], &mut coded);
            let mut out = Vec::new();
            decoder.decode(&coded, &mut out);
            assert_eq!(out.len(), 800);
            assert!(out.iter().all(|s| s.abs() < 64), "{rate:?}");
        }
    }

    #[test]
    fn rates_are_named_by_bits_and_kbps() {
        assert_eq!(Rate::from_kbps(32), Some(Rate::K32));
        assert_eq!(Rate::from_kbps(40), Some(Rate::K40));
        assert_eq!(Rate::from_kbps(8), None);
        assert_eq!(Rate::from_kbps(48), None);
        assert_eq!(Rate::from_bits(1), None);
        assert_eq!(Rate::K24.kbps(), 24);
    }
}
