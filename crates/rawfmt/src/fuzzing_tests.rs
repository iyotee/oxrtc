//! The fuzz target's harness on stable, under proptest, and the committed seeds.

use proptest::prelude::*;

use super::*;
use crate::fuzzing::sniff_bytes;
use crate::samples;

/// Cases per property: 1000 in `cargo test`, more with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// A real stream of some format, with its tail cut and a few bytes changed,
/// maybe with junk in front, behind a cut size.
fn plausible() -> impl Strategy<Value = Vec<u8>> {
    let all = samples::formats().into_iter().chain(samples::false_positives()).map(|(_, d)| d).collect::<Vec<_>>();
    (
        any::<u8>(),
        0..all.len(),
        prop::collection::vec(any::<u8>(), 0..24),
        prop::collection::vec((any::<usize>(), any::<u8>()), 0..4),
        any::<usize>(),
    )
        .prop_map(move |(seed, which, junk, flips, cut)| {
            let mut data = all.get(which).cloned().unwrap_or_default();
            for (at, value) in flips {
                if !data.is_empty() {
                    let len = data.len();
                    data[at % len] = value;
                }
            }
            data.truncate(cut % (data.len() + 1));
            let mut out = vec![seed];
            if seed % 5 == 0 {
                out.extend_from_slice(&junk);
            }
            out.extend_from_slice(&data);
            out
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_bytes_keep_the_sniffers_invariants(data in prop::collection::vec(any::<u8>(), 0..6000)) {
        prop_assert_eq!(sniff_bytes(&data), Ok(()));
    }

    #[test]
    fn real_streams_damaged_keep_the_sniffers_invariants(data in plausible()) {
        prop_assert_eq!(sniff_bytes(&data), Ok(()));
    }

    /// Lines a multipart head is made of, in any order, cut at every byte.
    #[test]
    fn multipart_like_heads_keep_the_sniffers_invariants(
        lines in prop::collection::vec(
            prop::sample::select(vec![
                "--", "-", "a", "b", " ", "=", ":", "?", "\"", "\r", "\n", "\r\n", "Content-Type: image/jpeg", "X-A: 1",
            ]),
            0..40,
        )
    ) {
        // A first byte of 0: the harness cuts after every byte.
        let data = [&b"\0"[..], lines.concat().as_bytes()].concat();
        prop_assert_eq!(sniff_bytes(&data), Ok(()));
        let named = [&b"\0--a b"[..], b"\r\n", lines.concat().as_bytes()].concat();
        prop_assert_eq!(sniff_bytes(&named), Ok(()));
    }

    /// The tokens the rules look for, strung in any order, cut at every byte:
    /// a verdict given on a few bytes is not taken back by others that spell a
    /// signature (found by a probe of this kind: a JPEG followed by `ftyp`).
    #[test]
    fn strings_of_the_rules_own_tokens_keep_the_sniffers_invariants(
        picks in prop::collection::vec(0..samples::tokens().len(), 1..16)
    ) {
        let tokens = samples::tokens();
        let mut data = vec![0u8];
        for pick in picks {
            data.extend_from_slice(tokens.get(pick).map_or(&[][..], |t| t));
        }
        prop_assert_eq!(sniff_bytes(&data), Ok(()));
    }

    /// A long text a server answers with is never a format.
    #[test]
    fn long_ascii_text_is_not_a_format(text in "[ -~\\n]{200,2000}") {
        prop_assume!(!text.starts_with("--") && !text.starts_with("YUV4MPEG2") && !text.starts_with("RIFF") && !text.starts_with("FLV"));
        let seen = sniff_at_end(text.as_bytes());
        prop_assert!(matches!(seen, Sniff::Not), "{:?}", seen);
    }
}

fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let mut seeds: Vec<(&'static str, Vec<u8>)> = Vec::new();
    for (name, data) in samples::formats().into_iter().chain(samples::false_positives()) {
        let name: &'static str = Box::leak(name.replace(' ', "_").into_boxed_str());
        // The first byte is the cut size; 31 gives 32-byte steps.
        seeds.push((name, [&[31u8][..], &data].concat()));
    }
    seeds
}

#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/raw_sniff");
    let found: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(!found.is_empty(), "no seed in {}", dir.display());
    for seed in found {
        assert_eq!(sniff_bytes(&std::fs::read(&seed).unwrap()), Ok(()), "{}", seed.display());
    }
}

#[test]
fn the_seeds_this_crate_writes_pass() {
    for (name, data) in seeds() {
        assert_eq!(sniff_bytes(&data), Ok(()), "{name}");
    }
}

/// Writes the seeds again (`cargo test -p oxrtc-rawfmt -- --ignored write_seeds`).
#[test]
#[ignore = "writes fuzz/seeds"]
fn write_seeds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/raw_sniff");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, data) in seeds() {
        std::fs::write(dir.join(name), data).unwrap();
    }
}
