//! The harness of the Opus decoder's fuzz target (`fuzz/fuzz_targets/opus_decode.rs`)
//! and its property tests: any bytes, taken as a script of packets and
//! losses, decode without a panic, to the sound the packet's TOC promised, and
//! a refused packet changes nothing.

use crate::opus::{Decoder, MAX_FRAME_MS, RATES};

/// The most samples a script may make: bounds the run, not the decoder.
const MAX_OUT: usize = 48_000 * 30;

/// One step of a script: a packet, or a loss to conceal.
pub enum Step<'a> {
    /// A packet as received.
    Packet(&'a [u8]),
    /// A packet lost: conceal this many samples.
    Lost(usize),
}

/// Runs `steps` through a decoder at `rate`: every refused packet gives
/// nothing, every packet exactly its TOC's samples, every concealment
/// exactly its request rounded down to 2.5 ms, at most [`MAX_FRAME_MS`] a
/// span, and the counters follow.
pub fn script(rate: u32, steps: &[Step<'_>]) -> Result<(), String> {
    let mut decoder = Decoder::new(rate).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let (mut refused, mut packets, mut concealed) = (0u64, 0u64, 0u64);
    for step in steps {
        let before = out.len();
        match step {
            Step::Packet(packet) => {
                let promised = decoder.packet_samples(packet);
                match (promised, decoder.decode(packet, &mut out)) {
                    (Ok(promised), Ok(got)) => {
                        if got != promised || out.len() - before != got {
                            return Err(format!("a packet promised {promised} samples, gave {got}"));
                        }
                        if got > Decoder::max_samples(rate) {
                            return Err(format!("{got} samples past {MAX_FRAME_MS} ms"));
                        }
                        packets += 1;
                    }
                    // The TOC reads, the body does not: libopus refuses the packet.
                    (Err(_) | Ok(_), Err(_)) => {
                        refused += 1;
                        if out.len() != before {
                            return Err("a refused packet gave samples".into());
                        }
                    }
                    (Err(promised), Ok(got)) => {
                        return Err(format!("the TOC was refused ({promised}), the decoder gave {got}"));
                    }
                }
            }
            Step::Lost(samples) => {
                let samples = samples % (Decoder::max_samples(rate) * 4 + 1);
                let got = decoder.conceal(samples, &mut out).map_err(|e| e.to_string())?;
                let quantum = decoder.quantum();
                if got != samples / quantum * quantum || out.len() - before != got {
                    return Err(format!("{samples} samples concealed as {got}"));
                }
                concealed += got as u64;
            }
        }
        if out.len() > MAX_OUT {
            out.clear();
        }
    }
    let stats = decoder.stats();
    if stats.packets != packets || stats.refused != refused || stats.concealed_samples != concealed {
        return Err(format!("counters {stats:?}, expected {packets} / {refused} / {concealed}"));
    }
    Ok(())
}

/// [`script`] from bytes: the first picks the rate, then each step is a
/// length byte and that many bytes; a length of 255 is a loss whose size
/// is the next two bytes.
pub fn opus_bytes(data: &[u8]) -> Result<(), String> {
    let Some((&pick, mut rest)) = data.split_first() else { return Ok(()) };
    let rate = RATES.get(usize::from(pick) % RATES.len()).copied().unwrap_or(48_000);
    let mut steps = Vec::new();
    while let Some((&len, tail)) = rest.split_first() {
        if len == 255 {
            let (size, tail) = tail.split_at(tail.len().min(2));
            steps.push(Step::Lost(size.iter().fold(0usize, |n, b| n * 256 + usize::from(*b))));
            rest = tail;
        } else {
            let (packet, tail) = tail.split_at(tail.len().min(usize::from(len)));
            steps.push(Step::Packet(packet));
            rest = tail;
        }
    }
    script(rate, &steps)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::opus::Encoder;

    fn cases() -> u32 {
        std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
    }

    #[test]
    fn real_packets_with_losses_pass_the_harness() {
        let mut encoder = Encoder::new(16_000).unwrap();
        let packets: Vec<Vec<u8>> = (0..10).map(|k| encoder.encode(&vec![(k * 300) as i16; 320]).unwrap()).collect();
        let mut steps: Vec<Step<'_>> = packets.iter().map(|p| Step::Packet(p)).collect();
        steps.insert(4, Step::Lost(320));
        steps.insert(7, Step::Packet(&[]));
        steps.insert(8, Step::Lost(100_000));
        assert_eq!(script(16_000, &steps), Ok(()));
        assert_eq!(opus_bytes(&[]), Ok(()));
    }

    #[test]
    fn fuzz_seeds_replay() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/opus_decode");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(opus_bytes(&data), Ok(()));
            seen += 1;
        }
        assert!(seen >= 3, "{seen} seeds");
    }

    /// Writes the seeds of the fuzz target: `cargo test -p oxrtc-audio write_opus_seeds -- --ignored`.
    #[test]
    #[ignore = "writes fuzz/seeds/opus_decode"]
    fn write_opus_seeds() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/opus_decode");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, pick, rate) in [("wideband_16k", 2u8, 16_000u32), ("fullband_48k", 4, 48_000)] {
            let mut encoder = Encoder::new(rate).unwrap();
            let frame = encoder.frame_samples();
            let mut data = vec![pick];
            for k in 0..12usize {
                if k == 5 {
                    data.extend([255, 0x01, 0x40]);
                }
                let signal: Vec<i16> =
                    (0..frame).map(|i| (((k * frame + i) as f64 * 0.2).sin() * 9000.0) as i16).collect();
                let packet = encoder.encode(&signal).unwrap();
                data.push(u8::try_from(packet.len()).unwrap());
                data.extend(packet);
            }
            std::fs::write(dir.join(name), data).unwrap();
        }
        std::fs::write(
            dir.join("dtx_and_garbage"),
            [2u8, 1, 0x98, 2, 0x98, 0x00, 3, 0x1B, 0x3F, 0x01, 0, 255, 0xFF, 0xFF],
        )
        .unwrap();
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// Any bytes, as a script.
        #[test]
        fn any_bytes_keep_the_decoders_promises(data in prop::collection::vec(any::<u8>(), 0..1500)) {
            prop_assert_eq!(opus_bytes(&data), Ok(()));
        }

        /// Packets of real shape: every TOC byte, code 0 to 3, a few bytes of body.
        #[test]
        fn any_toc_with_a_short_body(
            rate in 0u8..5,
            packets in prop::collection::vec((any::<u8>(), prop::collection::vec(any::<u8>(), 0..40)), 1..20),
        ) {
            let mut data = vec![rate];
            for (toc, body) in packets {
                data.push(u8::try_from(body.len() + 1).unwrap_or(41));
                data.push(toc);
                data.extend(body);
            }
            prop_assert_eq!(opus_bytes(&data), Ok(()));
        }
    }
}
