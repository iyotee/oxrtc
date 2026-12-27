//! `docs/HOOKS.md` and the code say the same thing: every kind has its row,
//! every row its kind, and every MediaMTX hook its event.

use std::collections::BTreeSet;

use crate::kind::EventKind;
use crate::mediamtx::HOOKS;

const DOC: &str = include_str!("../../../docs/HOOKS.md");

/// Rows of the Events table: (first cell, second cell), backticks removed.
fn rows() -> Vec<(String, String)> {
    let events = DOC.split("\n## Events").nth(1).unwrap_or("");
    let events = events.split("\n## ").next().unwrap_or("");
    events
        .lines()
        .filter(|l| l.starts_with("| `"))
        .map(|l| {
            let mut cells = l.trim_matches('|').split('|').map(|c| c.trim().replace('`', ""));
            (cells.next().unwrap_or_default(), cells.next().unwrap_or_default())
        })
        .collect()
}

fn wire(kind: EventKind) -> String {
    if kind == EventKind::External { "external.<name>".to_owned() } else { kind.name().to_owned() }
}

#[test]
fn every_kind_has_one_row_and_every_row_one_kind() {
    let in_doc: Vec<String> = rows().into_iter().map(|(name, _)| name).collect();
    let in_code: Vec<String> = EventKind::ALL.iter().map(|k| wire(*k)).collect();
    assert_eq!(in_doc, in_code, "docs/HOOKS.md's Events table and EventKind::ALL, in order");
    let unique: BTreeSet<_> = in_doc.iter().collect();
    assert_eq!(unique.len(), in_doc.len());
}

#[test]
fn the_doc_names_the_mediamtx_hook_of_each_event_the_table_maps() {
    for row in HOOKS {
        let found = rows().into_iter().find(|(name, _)| *name == wire(row.kind));
        assert_eq!(
            found.map(|(_, hook)| hook),
            Some(row.hook.to_owned()),
            "{} is {} in mediamtx.rs",
            row.kind.name(),
            row.hook
        );
    }
    let with_hook = rows().iter().filter(|(_, hook)| hook != "(none)").count();
    assert_eq!(with_hook, HOOKS.len(), "a doc row names a MediaMTX hook mediamtx.rs does not know");
}

#[test]
fn the_doc_counts_what_the_code_holds() {
    let none = rows().iter().filter(|(_, hook)| hook == "(none)").count();
    assert!(DOC.contains(&format!("{none} events have no MediaMTX hook at all")));
    assert!(DOC.contains("MediaMTX has thirteen hook keys"));
    assert_eq!(HOOKS.len(), 13);
}
