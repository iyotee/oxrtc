//! The harness of the ADPCM codecs' fuzz target (`fuzz/fuzz_targets/audio_adpcm.rs`)
//! and its property tests: any bytes decode, and any samples encode, without
//! a panic, to the length the codec promises, the same whatever the cuts of
//! the stream and the same from one run to the next.

use crate::g722::{Decoder, Encoder};
use crate::g726::{self, Packing, Rate};

/// `coded` through a G.722 decoder in pieces of `chunk` bytes.
fn decode(chunk: usize, coded: &[u8]) -> Vec<i16> {
    let mut decoder = Decoder::new();
    let mut out = Vec::new();
    for piece in coded.chunks(chunk.max(1)) {
        let before = out.len();
        decoder.decode(piece, &mut out);
        if out.len() - before != piece.len() * 2 {
            return Vec::new();
        }
    }
    out
}

/// `samples` through a G.722 encoder in pieces of `chunk` samples.
fn encode(chunk: usize, samples: &[i16]) -> Vec<u8> {
    let mut encoder = Encoder::new();
    let mut out = Vec::new();
    for piece in samples.chunks(chunk.max(1)) {
        encoder.encode(piece, &mut out);
    }
    out
}

/// G.722 on `data` read as a code stream, and read as samples: two samples a
/// byte out of the decoder, a byte a pair out of the encoder, the same in
/// pieces of `chunk` as in one piece, and the same twice.
pub fn g722(chunk: usize, data: &[u8]) -> Result<(), String> {
    let whole = decode(usize::MAX, data);
    if whole.len() != data.len() * 2 {
        return Err(format!("{} samples from {} bytes", whole.len(), data.len()));
    }
    if decode(chunk, data) != whole {
        return Err(format!("pieces of {chunk} bytes decode differently from one piece"));
    }
    if decode(usize::MAX, data) != whole {
        return Err("the decoder is not deterministic".into());
    }
    let samples: Vec<i16> = data.as_chunks::<2>().0.iter().map(|&pair| i16::from_le_bytes(pair)).collect();
    let coded = encode(usize::MAX, &samples);
    if coded.len() != samples.len() / 2 {
        return Err(format!("{} bytes from {} samples", coded.len(), samples.len()));
    }
    if encode(chunk, &samples) != coded {
        return Err(format!("pieces of {chunk} samples encode differently from one piece"));
    }
    if decode(chunk, &coded).len() != coded.len() * 2 {
        return Err("the encoder's own bytes do not decode to two samples a byte".into());
    }
    Ok(())
}

/// G.726 at `rate` and `packing` on `data` read as a code stream, and read
/// as samples: a sample a code word out of the decoder, the same in pieces
/// of `chunk` bytes as in one piece (the bits that do not make a code word
/// wait), the same twice, saturated exactly as the wide value says; whole
/// code words (`bits` bytes for 8 samples) out of the encoder, the same in
/// pieces of `chunk` samples, and decodable to what the encoder was fed;
/// and the two packings are each other's reverse.
pub fn g726(rate: Rate, packing: Packing, chunk: usize, data: &[u8]) -> Result<(), String> {
    let bits = usize::from(rate.bits());
    let decode = |chunk: usize, coded: &[u8]| {
        let mut decoder = g726::Decoder::new(rate, packing);
        let mut out = Vec::new();
        for piece in coded.chunks(chunk.max(1)) {
            decoder.decode(piece, &mut out);
        }
        out
    };
    let whole = decode(usize::MAX, data);
    if whole.len() != data.len() * 8 / bits {
        return Err(format!("{} samples from {} bytes at {bits} bits", whole.len(), data.len()));
    }
    if decode(chunk, data) != whole {
        return Err(format!("pieces of {chunk} bytes decode differently from one piece"));
    }
    let codes = g726::unpack(data, rate, packing);
    if codes.len() != whole.len() {
        return Err(format!("{} code words but {} samples", codes.len(), whole.len()));
    }
    let mut wide = g726::Decoder::new(rate, packing);
    for (&code, &sample) in codes.iter().zip(&whole) {
        if i32::from(sample) != wide.decode_code_wide(code).clamp(-32768, 32767) {
            return Err("the wide and the saturated decoders disagree".into());
        }
    }
    let samples: Vec<i16> = data.as_chunks::<2>().0.iter().map(|&pair| i16::from_le_bytes(pair)).collect();
    let encode = |chunk: usize| {
        let mut encoder = g726::Encoder::new(rate, packing);
        let mut out = Vec::new();
        for piece in samples.chunks(chunk.max(1)) {
            encoder.encode(piece, &mut out);
        }
        out
    };
    let coded = encode(usize::MAX);
    if coded.len() != samples.len() * bits / 8 {
        return Err(format!("{} bytes from {} samples at {bits} bits", coded.len(), samples.len()));
    }
    if encode(chunk) != coded {
        return Err(format!("pieces of {chunk} samples encode differently from one piece"));
    }
    if decode(usize::MAX, &coded).len() != coded.len() * 8 / bits {
        return Err("the encoder's own bytes do not decode to a sample a code word".into());
    }
    let other = if packing == Packing::Le { Packing::Be } else { Packing::Le };
    let whole_bytes = data.len() - data.len() % bits;
    let head = data.get(..whole_bytes).unwrap_or_default();
    if g726::repack(&g726::repack(head, rate, packing, other), rate, other, packing) != head {
        return Err("repacking to the other packing and back changes the bytes".into());
    }
    Ok(())
}

/// [`g722`] from bytes: the first picks the piece size, the rest is the data.
/// [`g726`] too, at the rate and packing the second byte picks.
pub fn adpcm_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&chunk, rest)) = data.split_first() else { return Ok(()) };
    g722(usize::from(chunk) + 1, rest)?;
    let Some((&pick, rest)) = rest.split_first() else { return Ok(()) };
    let rate = Rate::ALL.get(usize::from(pick & 3)).copied().unwrap_or(Rate::K32);
    let packing = if pick & 4 == 0 { Packing::Le } else { Packing::Be };
    g726(rate, packing, usize::from(chunk) + 1, rest)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Cases per property: 1000 in `cargo test`, more for a soak run with
    /// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
    fn cases() -> u32 {
        std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
    }

    /// Every seed of the fuzz target passes its harness.
    #[test]
    fn fuzz_seeds_replay() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/audio_adpcm");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let path = entry.unwrap().path();
            let data = std::fs::read(&path).unwrap();
            assert_eq!(adpcm_bytes(&data), Ok(()), "{}", path.display());
            replayed += 1;
        }
        assert!(replayed >= 3, "only {replayed} seeds under {}", seeds.display());
    }

    /// An endless 0xFF, and the extremes, never overflow: the arithmetic
    /// saturates (the debug build of the tests checks every operation).
    #[test]
    fn extremes_saturate() {
        for byte in [0x00u8, 0xFF, 0x80, 0x7F, 0x3F, 0xC0] {
            assert_eq!(g722(7, &vec![byte; 20_000]), Ok(()), "{byte:#x}");
        }
        let alternating: Vec<u8> = (0..20_000).map(|i| if i % 2 == 0 { 0xFF } else { 0x7F }).collect();
        assert_eq!(g722(64, &alternating), Ok(()));
        for rate in Rate::ALL {
            for packing in [Packing::Le, Packing::Be] {
                for byte in [0x00u8, 0xFF, 0x80, 0x7F, 0x55, 0xAA] {
                    assert_eq!(g726(rate, packing, 5, &vec![byte; 20_000]), Ok(()), "{rate:?} {packing:?} {byte:#x}");
                }
                assert_eq!(g726(rate, packing, 64, &alternating), Ok(()));
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn any_bytes_hold_the_contract(chunk in 1usize..300, data in prop::collection::vec(any::<u8>(), 0..3000)) {
            prop_assert_eq!(g722(chunk, &data), Ok(()));
        }

        #[test]
        fn g726_holds_the_contract(
            rate in 0usize..4,
            be in any::<bool>(),
            chunk in 1usize..300,
            data in prop::collection::vec(any::<u8>(), 0..3000),
        ) {
            let packing = if be { Packing::Be } else { Packing::Le };
            prop_assert_eq!(g726(Rate::ALL[rate], packing, chunk, &data), Ok(()));
        }

        #[test]
        fn any_first_byte_picks_a_piece_size(data in prop::collection::vec(any::<u8>(), 0..600)) {
            prop_assert_eq!(adpcm_bytes(&data), Ok(()));
        }
    }
}
