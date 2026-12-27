//! Every name of `tests/data/name_corpus.tsv` (about 300, written by
//! `scripts/paths_names.py` from `mediamtx --validate-conf` of MediaMTX
//! 1.21.3): a [`ClientPathName`] is MediaMTX's grammar, a [`StreamName`] takes
//! every name MediaMTX takes and the freedom go2rtc measured, and neither type
//! lets through a name the shared structure forbids.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

#[path = "common/corpus.rs"]
mod corpus;

use oxrtc_core::paths::{ClientPathName, MAX_CLIENT_PATH_LEN, StreamName};

#[test]
fn a_client_path_is_mediamtxs_grammar_line_by_line() {
    let lines = corpus::read("name_corpus.tsv");
    assert!(lines.len() >= 280, "{} names", lines.len());
    let mut wrong = Vec::new();
    for line in lines.iter().filter(|line| !line.text.starts_with('~')) {
        let ours = ClientPathName::parse(&line.text).is_ok();
        // oxrtc's own bounds, which MediaMTX does not have: 256 bytes, and
        // the namespace of its own transcoders.
        let ours_only_refusal = line.text.len() > MAX_CLIENT_PATH_LEN || line.text.starts_with("_publish");
        if line.accepted != ours && !(line.accepted && !ours && ours_only_refusal) {
            wrong.push(format!("{:?}: MediaMTX {}, oxrtc {}", line.text, line.accepted, ours));
        }
    }
    assert!(wrong.is_empty(), "{} differences:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn a_stream_name_takes_every_name_mediamtx_takes() {
    for line in corpus::read("name_corpus.tsv") {
        if line.accepted && !line.text.starts_with("_publish") && line.text.len() <= 256 {
            assert!(StreamName::parse(&line.text).is_ok(), "{:?}", line.text);
        }
    }
}

#[test]
fn a_stream_name_never_holds_what_ends_a_path() {
    for line in corpus::read("name_corpus.tsv") {
        if let Ok(name) = StreamName::parse(&line.text) {
            let text = name.as_str();
            assert!(!text.contains(['?', '#', '\\']) && !text.chars().any(char::is_control), "{text:?}");
            assert!(!text.starts_with('/') && !text.ends_with('/'), "{text:?}");
            assert!(!text.split('/').any(|s| s == "." || s == ".."), "{text:?}");
        }
    }
}
