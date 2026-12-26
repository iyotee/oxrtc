//! `PathTable::find` against a real MediaMTX 1.21.3: `tests/data/find_golden.tsv`
//! (written by `scripts/paths_find_golden.py`) holds, for two gateways (`A`:
//! eleven entries; `B`: the same plus `all_others`), the entry each of about a
//! hundred names was served by (`confName` read back from `/v3/paths/get`,
//! `-` where the gateway refused the name). The table built from the same
//! entries must answer every name with the same entry.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::BTreeMap;

use oxrtc_core::paths::{PathDefaults, PathPartial, PathTable};

struct Golden {
    entries: BTreeMap<String, Vec<String>>,
    answers: Vec<(String, String, String)>,
}

fn golden() -> Golden {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/find_golden.tsv")).unwrap();
    let mut entries: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut answers = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["#entry", config, key] => entries.entry((*config).to_owned()).or_default().push((*key).to_owned()),
            [config, name, key] => answers.push(((*config).to_owned(), (*name).to_owned(), (*key).to_owned())),
            _ => panic!("a line of three columns or an #entry line: {line:?}"),
        }
    }
    Golden { entries, answers }
}

fn table(keys: &[String]) -> PathTable {
    let entries: Vec<(String, PathPartial)> = keys.iter().map(|key| (key.clone(), PathPartial::default())).collect();
    PathTable::build(&PathDefaults::default(), &entries).unwrap()
}

#[test]
fn every_name_is_served_by_the_entry_mediamtx_chose() {
    let golden = golden();
    assert_eq!(golden.entries.get("A").map(Vec::len), Some(11));
    assert_eq!(golden.entries.get("B").map(Vec::len), Some(12));
    let tables: BTreeMap<&String, PathTable> =
        golden.entries.iter().map(|(config, keys)| (config, table(keys))).collect();
    assert!(golden.answers.len() >= 180, "{} answers", golden.answers.len());
    let mut wrong = Vec::new();
    for (config, name, expected) in &golden.answers {
        let ours = match tables[config].find(name) {
            Ok(found) => found.entry().text().to_owned(),
            Err(_) => "-".to_owned(),
        };
        if &ours != expected {
            wrong.push(format!("{config} {name:?}: MediaMTX {expected}, oxrtc {ours}"));
        }
    }
    assert!(wrong.is_empty(), "{} differences:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn the_golden_covers_each_way_a_name_is_found_and_refused() {
    let golden = golden();
    let served: Vec<&str> = golden.answers.iter().filter(|(c, ..)| c == "B").map(|(_, _, key)| key.as_str()).collect();
    for needed in ["cam1", "a/b/c", "~^cam(\\d+)$", "~^cam.*$", "~cam", "~^live/(.+)$", "~(?i)^up", "all_others"] {
        assert!(served.contains(&needed), "no name is served by {needed}");
    }
    assert!(golden.answers.iter().any(|(c, _, key)| c == "A" && key == "-"), "no refused name");
    assert!(!golden.answers.iter().any(|(c, _, key)| c == "B" && key == "-"), "the alias refuses nothing");
}

#[test]
fn the_captures_are_what_the_golden_names_would_substitute() {
    let golden = golden();
    let table = table(&golden.entries["A"]);
    assert_eq!(table.find("cam12").unwrap().captures(), ["12"]);
    assert_eq!(table.find("live/a/b").unwrap().captures(), ["a/b"]);
    assert_eq!(table.find("b/x").unwrap().captures(), ["b"]);
    assert!(table.find("cam1").unwrap().captures().is_empty());
}
