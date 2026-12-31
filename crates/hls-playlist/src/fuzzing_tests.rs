//! The `hls_playlist` harness on stable, under proptest: random bytes, valid
//! playlists cut and mutated, and the committed seeds.

use proptest::prelude::*;

use super::fuzzing::{attribute_bytes, playlist_bytes, templates};
use super::fuzzing_window::window_bytes;

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// Text that looks like a playlist: tags, attribute lists and URIs glued together.
fn playlistish() -> impl Strategy<Value = String> {
    let piece = prop::sample::select(vec![
        "#EXTM3U\n",
        "#EXTINF:",
        "#EXT-X-STREAM-INF:",
        "#EXT-X-MEDIA:TYPE=AUDIO,",
        "#EXT-X-KEY:METHOD=AES-128,",
        "#EXT-X-DEFINE:NAME=\"a\",VALUE=\"{$a}{$a}\"\n",
        "{$a}",
        "BANDWIDTH=",
        "CODECS=\"avc1.64001F,mp4a.40.2\"",
        "URI=\"u\"",
        "RESOLUTION=640x360",
        "\n",
        "\r\n",
        ",",
        "\"",
        "10.5",
        "x.ts\n",
        "#EXT-X-BYTERANGE:5@",
        "0x00",
    ]);
    prop::collection::vec(piece, 0..40).prop_map(|v| v.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn random_bytes(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(playlist_bytes(&data), Ok(()));
        prop_assert_eq!(attribute_bytes(&data), Ok(()));
    }

    #[test]
    fn playlist_shaped_text(text in playlistish()) {
        prop_assert_eq!(playlist_bytes(format!("#EXTM3U\n{text}").as_bytes()), Ok(()));
        prop_assert_eq!(attribute_bytes(text.as_bytes()), Ok(()));
    }

    #[test]
    fn random_runs_of_reloads(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(window_bytes(&data), Ok(()));
    }

    #[test]
    fn mutated_templates(
        choice in any::<u8>(),
        flips in prop::collection::vec((any::<u16>(), any::<u8>()), 0..12),
        cut in any::<u16>(),
    ) {
        let all = templates();
        let mut data = all[usize::from(choice) % all.len()].clone();
        for (at, xor) in flips {
            let len = data.len();
            data[usize::from(at) % len] ^= xor;
        }
        let keep = usize::from(cut) % (data.len() + 1);
        data.truncate(keep.max(1));
        prop_assert_eq!(playlist_bytes(&data), Ok(()));
    }
}

#[test]
fn the_templates_parse() {
    for template in templates() {
        assert_eq!(playlist_bytes(&template), Ok(()));
        assert!(crate::parse(&template, &crate::Limits::default()).is_ok(), "{}", String::from_utf8_lossy(&template));
    }
}

#[test]
fn the_committed_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/hls_playlist");
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    let mut seen = 0;
    for entry in entries.flatten() {
        let data = std::fs::read(entry.path()).unwrap();
        assert_eq!(playlist_bytes(&data), Ok(()), "{}", entry.path().display());
        seen += 1;
    }
    assert!(seen > 0, "fuzz/seeds/hls_playlist is empty");
}

#[test]
fn the_committed_window_seeds_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/hls_window");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let data = std::fs::read(entry.path()).unwrap();
        assert_eq!(window_bytes(&data), Ok(()), "{}", entry.path().display());
        seen += 1;
    }
    assert!(seen > 0, "fuzz/seeds/hls_window is empty");
}
