//! `docs/PATHS.md` holds every key of a path, with its default, and no other
//! (plan N-PATHS-REGEX, PF1): the page and the key table cannot drift apart.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::BTreeMap;

use oxrtc_api::config::{Deprecated, PATH_KEYS, parse};

fn page() -> String {
    let path: std::path::PathBuf = [env!("CARGO_MANIFEST_DIR"), "..", "..", "docs", "PATHS.md"].iter().collect();
    std::fs::read_to_string(path).unwrap()
}

/// Key -> (default cell, notes cell) of every table row of the page.
fn rows(page: &str) -> BTreeMap<String, (String, String)> {
    let mut rows = BTreeMap::new();
    for line in page.lines().filter(|l| l.starts_with("| `")) {
        let cells: Vec<&str> = line.trim_matches('|').split(" | ").map(str::trim).collect();
        let key = cells[0].trim_matches('`').trim_matches('|').trim().trim_matches('`').to_owned();
        if cells.len() == 4 {
            assert!(rows.insert(key.clone(), (cells[2].to_owned(), cells[3].to_owned())).is_none(), "{key} twice");
        }
    }
    rows
}

#[test]
fn every_key_of_the_table_is_documented_with_its_default_and_no_other() {
    let rows = rows(&page());
    for spec in PATH_KEYS {
        let (default, notes) = rows.get(spec.name).unwrap_or_else(|| panic!("{} is not in docs/PATHS.md", spec.name));
        let shown = if spec.default.is_empty() { "(empty)".to_owned() } else { format!("`{}`", spec.default) };
        assert_eq!(default, &shown, "the default of {}", spec.name);
        assert_eq!(spec.deprecated != Deprecated::No, notes.contains("deprecated"), "the notes of {}", spec.name);
    }
    assert_eq!(rows.len(), PATH_KEYS.len(), "a row of docs/PATHS.md is not a key");
}

#[test]
fn the_examples_parse_without_a_warning() {
    let page = page();
    let mut rest = page.as_str();
    let mut examples = 0;
    while let Some(start) = rest.find("```yaml\n") {
        let body = &rest[start + 8..];
        let end = body.find("```").unwrap();
        let (_, said) = parse(&body[..end]).unwrap_or_else(|e| panic!("{e}: {}", &body[..end]));
        assert!(said.is_empty(), "{said:?}");
        examples += 1;
        rest = &body[end + 3..];
    }
    assert!(examples >= 1);
}
