//! `paths:` and `pathDefaults:` held to MediaMTX 1.21.3 on a corpus of files
//! (plan N-PATHS-REGEX, PF1): `tests/data/paths_files/*.yml`, each with what
//! `mediamtx --validate-conf` said in `expected.tsv`
//! (`scripts/paths_files.py` writes both). oxrtc's parser accepts what
//! MediaMTX accepts and refuses what it refuses, and where the refusal is a
//! rule of `path.go` (not a JSON or YAML type error) it says the same words.
//! Every difference is listed here with its reason (D(D)); a listed
//! difference that no longer differs fails the test.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use oxrtc_api::config::parse;

fn data() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "tests", "data", "paths_files"].iter().collect()
}

/// File, what differs, why. `verdict`: oxrtc and MediaMTX disagree on
/// accept/refuse. `words`: they agree but oxrtc says it differently.
const DIFFERENCES: &[(&str, &str, &str)] = &[
    (
        "always-bad-codec",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "always-g711-rate",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "always-h264-rate",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "credential-bad-chars",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "credential-redacted",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "credential-sha256-bad",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "forward-moq-bad",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "moq-transport-bad",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "networks-bad",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "record-format-bad",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "rtsp-range-bad",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "rtsp-transport-bad",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "source-bad",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "source-redacted-user",
        "words",
        "oxrtc names the key and the accepted set; MediaMTX names the rule in its own words around the value, which oxrtc never prints",
    ),
    (
        "doc-03-07_always_available",
        "verdict",
        "MediaMTX opens alwaysAvailableFile while validating; the parser reads no disk, the file is opened when the path is built (PF2) and a missing one refuses the load there",
    ),
    (
        "forward-token-redacted",
        "verdict",
        "the word is refused as a value by oxrtc so that a configuration read back from the API (which prints secrets as that word) cannot overwrite a secret with it (plan 3.7, M9); MediaMTX stores it",
    ),
    (
        "passphrase-redacted",
        "verdict",
        "the word is refused as a value by oxrtc so that a configuration read back from the API (which prints secrets as that word) cannot overwrite a secret with it (plan 3.7, M9); MediaMTX stores it",
    ),
    (
        "source-redacted-srt",
        "verdict",
        "the word is refused as a value by oxrtc so that a configuration read back from the API (which prints secrets as that word) cannot overwrite a secret with it (plan 3.7, M9); MediaMTX stores it",
    ),
    (
        "whep-token-redacted",
        "verdict",
        "the word is refused as a value by oxrtc so that a configuration read back from the API (which prints secrets as that word) cannot overwrite a secret with it (plan 3.7, M9); MediaMTX stores it",
    ),
    (
        "size-99999999999-t",
        "verdict",
        "MediaMTX reads 99999999999T into a wrapped 64-bit size (a negative or tiny cap); oxrtc refuses a size of 2^63 bytes or more",
    ),
];

fn expected() -> BTreeMap<String, (bool, String)> {
    let text = std::fs::read_to_string(data().join("expected.tsv")).unwrap();
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|line| {
            let mut cells = line.splitn(3, '\t');
            let name = cells.next().unwrap().to_owned();
            let ok = cells.next().unwrap() == "ok";
            (name, (ok, cells.next().unwrap_or("").to_owned()))
        })
        .collect()
}

/// A MediaMTX message that is a type error of its JSON or YAML reader, not a
/// rule of `path.go`: only its verdict is compared.
fn is_reader_noise(message: &str) -> bool {
    message.starts_with("json:")
        || message.starts_with("[")
        || message.starts_with("time:")
        || message.starts_with("byte quantity")
}

/// A message without the values it quotes: MediaMTX echoes the offending
/// value (`'ftp://x' is not a valid RTSP URL`), oxrtc names the key and never
/// the value, since a source holds a password. The rule is what is left.
fn rule_of(message: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    for c in message.chars() {
        match (c, quoted) {
            ('\'', false) => {
                quoted = true;
                out.push('\'');
            }
            ('\'', true) => {
                quoted = false;
                out.push('\'');
            }
            (_, true) => {}
            (c, false) => out.push(c),
        }
    }
    out
}

#[test]
fn oxrtc_reads_every_file_as_mediamtx_does() {
    let expected = expected();
    assert!(expected.len() >= 200, "{} files", expected.len());
    let mut unlisted = Vec::new();
    let mut seen_differences = Vec::new();
    for (name, (mediamtx_ok, message)) in &expected {
        let text = std::fs::read_to_string(data().join(format!("{name}.yml"))).unwrap();
        let ours = parse(&text);
        let listed = DIFFERENCES.iter().find(|(file, _, _)| file == name);
        let difference = match (&ours, mediamtx_ok) {
            (Ok(_), false) => Some(("verdict", "accepted, MediaMTX refuses".to_owned())),
            (Err(e), true) => Some(("verdict", format!("refused ({e}), MediaMTX accepts"))),
            (Err(e), false) if !is_reader_noise(message) && !rule_of(&e.to_string()).contains(&rule_of(message)) => {
                Some(("words", format!("{e} / {message}")))
            }
            _ => None,
        };
        match (difference, listed) {
            (None, None) => {}
            (None, Some(_)) => unlisted.push(format!("{name}: listed as a difference, but there is none")),
            (Some((kind, what)), None) => unlisted.push(format!("{name}: {kind}: {what}")),
            (Some((kind, _)), Some((_, listed_kind, _))) => {
                assert_eq!(kind, *listed_kind, "{name}");
                seen_differences.push(name.clone());
            }
        }
    }
    assert!(unlisted.is_empty(), "{} differences:\n{}", unlisted.len(), unlisted.join("\n"));
    for (file, _, reason) in DIFFERENCES {
        assert!(!reason.is_empty() && expected.contains_key(*file), "{file}");
    }
}

#[test]
fn the_shipped_path_section_is_read_and_holds_every_key_of_the_table() {
    let text = std::fs::read_to_string(data().join("shipped-sections.yml")).unwrap();
    let (config, said) = parse(&text).unwrap();
    // pathDefaults of the shipped file writes every key of `Path`, deprecated ones apart
    // (MediaMTX marks the per-path credentials `deprecated:"true"` and leaves them out).
    let given: Vec<&str> = config.paths.defaults.iter().map(|(key, _)| key).collect();
    for spec in oxrtc_api::config::PATH_KEYS {
        if spec.deprecated == oxrtc_api::config::Deprecated::No
            && !matches!(spec.family, oxrtc_api::config::Family::Oxrtc | oxrtc_api::config::Family::Auth)
        {
            assert!(
                given.contains(&spec.name) || is_commented_out_in_shipped(spec.name),
                "{} is not in the shipped section",
                spec.name
            );
        }
    }
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(config.paths.entries.len(), 1);
}

/// MediaMTX's own file leaves a few keys as comments or empty values.
fn is_commented_out_in_shipped(key: &str) -> bool {
    let text = std::fs::read_to_string(data().join("shipped-sections.yml")).unwrap();
    text.lines()
        .any(|l| l.trim_start().starts_with(&format!("{key}:")) || l.trim_start().starts_with(&format!("# {key}:")))
}
