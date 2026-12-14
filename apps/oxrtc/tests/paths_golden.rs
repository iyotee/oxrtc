//! The goldens of the paths differential rig (`scripts/paths_diff/`, plan N-PATHS-REGEX PE1): what MediaMTX 1.21.3 did
//! for each case, recorded once and committed, so that CI never needs MediaMTX.
//!
//! This file holds the goldens to their own shape: the one fixed contract between the recorder (Python, run by hand
//! against the real binary) and every replay written in Rust. A replay against oxrtc's parser and table - the rows the
//! engine can answer from the table alone: refusal, selected entry, captures - is added to this file by the step that
//! lands the parser (PC1, PC2, PF1) and grows with each later step; the case list is the acceptance list of the gap.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::path::PathBuf;

use serde_json::Value;

/// How many cases the rig starts with (plan PE1: "60 cases to start").
const AT_LEAST: usize = 60;
/// The MediaMTX the goldens were recorded on.
const SERVER: &str = "v1.21.3";
/// The M-facts of plan section 2 that have a live row (M11 is the flag the rig itself uses, M12 belongs to F20).
const FACTS: [&str; 11] = ["M1", "M2", "M3", "M4", "M5", "M6", "M7", "M8", "M9", "M10", "M13"];

fn dir() -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "tests", "data", "paths_golden"].iter().collect()
}

fn goldens() -> Vec<(String, Value, String)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{stem}: {e}"));
        out.push((stem, value, text));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[test]
fn there_are_enough_cases_and_each_pins_a_fact() {
    let all = goldens();
    assert!(all.len() >= AT_LEAST, "{} goldens, the rig starts with {AT_LEAST}", all.len());
    let mut pinned = std::collections::BTreeSet::new();
    for (stem, g, _) in &all {
        let facts = g["facts"].as_array().unwrap_or_else(|| panic!("{stem}: facts"));
        assert!(!facts.is_empty(), "{stem}: a case that pins nothing");
        pinned.extend(facts.iter().filter_map(|f| f.as_str().map(str::to_owned)));
    }
    for fact in FACTS {
        assert!(pinned.contains(fact), "no case pins {fact}");
    }
}

#[test]
fn every_golden_has_the_shape_a_replay_reads() {
    for (stem, g, _) in goldens() {
        assert_eq!(g["schema"], 1, "{stem}");
        assert_eq!(g["id"], stem.as_str(), "{stem}: the id is the file name");
        assert_eq!(g["server"], SERVER, "{stem}");
        assert!(g["note"].as_str().is_some_and(|n| !n.is_empty()), "{stem}: a note says what the case pins");
        assert!(g["file"].as_str().is_some_and(|f| !f.is_empty()), "{stem}: the file the replay parses");
        let validate = &g["validate"];
        let accepted = validate["accepted"].as_bool().unwrap_or_else(|| panic!("{stem}: validate.accepted"));
        if accepted {
            assert!(validate.get("message").is_none(), "{stem}");
        } else {
            let message = validate["message"].as_str().unwrap_or_default();
            assert!(!message.is_empty(), "{stem}: a refusal has its words");
            assert!(g.get("names").is_none() && g.get("actions").is_none(), "{stem}: a refused file starts nothing");
        }
    }
}

#[test]
fn every_probe_has_an_outcome_class() {
    let classes = ["plays", "described", "refused", "redirect", "timeout", "closed", "no-frames"];
    let mut probes = 0;
    for (stem, g, _) in goldens() {
        let mut entries: Vec<&Value> = g["names"].as_object().map(|m| m.values().collect()).unwrap_or_default();
        entries
            .extend(g["actions"].as_array().into_iter().flatten().filter(|a| a["do"] == "read" || a["do"] == "hold"));
        for entry in entries {
            let class = entry["outcome"]["class"].as_str().unwrap_or_else(|| panic!("{stem}: an outcome has a class"));
            assert!(classes.contains(&class), "{stem}: class {class}");
            probes += 1;
        }
    }
    assert!(probes >= 90, "{probes} probes in all");
}

#[test]
fn no_golden_holds_a_port_a_time_or_a_path_of_this_machine() {
    for (stem, _, text) in goldens() {
        let mut rest = text.as_str();
        while let Some(i) = rest.find("127.0.0.1:") {
            rest = &rest[i + "127.0.0.1:".len()..];
            assert!(!rest.starts_with(|c: char| c.is_ascii_digit()), "{stem}: a port that changes on every run");
        }
        for needle in ["T20", "AppData", "C:\\\\", "K:\\\\", "paths-diff-"] {
            assert!(!text.contains(needle), "{stem}: {needle}");
        }
    }
}
