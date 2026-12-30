//! Every playlist of `tests/corpus` parses, is the kind its name says, and
//! writes back to a text that parses to the same playlist.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use oxrtc_hls_playlist::{Limits, Playlist, parse};

fn corpus() -> Vec<(String, Vec<u8>)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        // `traces/` beside them is another test's.
        .filter(|e| e.path().is_file())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap()))
        .collect();
    files.sort();
    files
}

#[test]
fn every_playlist_of_the_corpus_reads_and_writes_back_equal() {
    let files = corpus();
    assert!(files.len() >= 8, "{} files", files.len());
    let limits = Limits::default();
    for (name, bytes) in &files {
        match parse(bytes, &limits).unwrap_or_else(|e| panic!("{name}: {e}")) {
            Playlist::Media(m) => {
                assert!(!name.contains("master"), "{name}");
                let Ok(Playlist::Media(again)) = parse(m.to_text().as_bytes(), &limits) else { panic!("{name}") };
                assert_eq!(
                    (again.segments, again.markers, again.dateranges),
                    (m.segments, m.markers, m.dateranges),
                    "{name}"
                );
            }
            Playlist::Master(m) => {
                assert!(name.contains("master"), "{name}");
                let Ok(Playlist::Master(again)) = parse(m.to_text().as_bytes(), &limits) else { panic!("{name}") };
                assert_eq!((again.variants, again.renditions), (m.variants, m.renditions), "{name}");
            }
        }
    }
}
