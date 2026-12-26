use std::time::Duration;

use super::*;
use crate::paths::{Family, FamilyValue, PathDefaults, PathPartial, Secret, Slot};

fn source(text: &str) -> PathPartial {
    PathPartial { source: Some(Secret::new(text)), ..PathPartial::default() }
}

fn build(defaults: &PathDefaults, entries: &[(&str, PathPartial)]) -> PathTable {
    let entries: Vec<(String, PathPartial)> = entries.iter().map(|(k, p)| ((*k).to_owned(), p.clone())).collect();
    PathTable::build(defaults, &entries).unwrap()
}

fn one(entry: PathPartial) -> PathTable {
    build(&PathDefaults::default(), &[("cam", entry)])
}

fn change(old: PathPartial, new: PathPartial) -> EntryChange {
    let plan = PathTable::diff(&one(old), &one(new));
    assert_eq!(plan.entries.len(), 1);
    plan.entries.first().map(|(_, c)| *c).unwrap()
}

fn slot(key: &str, family: Family, value: FamilyValue) -> PathPartial {
    let mut p = source("rtsp://h/x");
    p.slots.insert(key.to_owned(), Slot::new(family, value));
    p
}

#[test]
fn a_table_against_itself_changes_nothing() {
    let t = build(
        &PathDefaults::default(),
        &[
            ("a", source("rtsp://h/a")),
            ("~^b(.+)$", PathPartial { on_demand: Some(true), ..source("rtsp://h/$G1") }),
            ("all_others", PathPartial::default()),
        ],
    );
    let plan = PathTable::diff(&t, &t.clone());
    assert!(plan.is_noop() && !plan.needs_rematch());
    assert_eq!(plan.entries.len(), 3);
    assert!(plan.entries.iter().all(|(_, c)| *c == EntryChange::Unchanged));
    assert_eq!(plan.defaults, Change::Unchanged);
}

#[test]
fn only_a_change_of_the_sources_recreates_the_stream() {
    let base = source("rtsp://h/x");
    assert_eq!(change(base.clone(), source("rtsp://h/y")), EntryChange::Recreate);
    let list = PathPartial { sources: Some(vec![Secret::new("rtsp://h/x")]), ..PathPartial::default() };
    assert_eq!(change(base.clone(), list), EntryChange::Unchanged, "one source, written as `source` or `sources`");
    let two = PathPartial {
        sources: Some(vec![Secret::new("rtsp://h/x"), Secret::new("rtsp://h/y")]),
        ..PathPartial::default()
    };
    assert_eq!(change(base.clone(), two), EntryChange::Recreate);
    assert_eq!(change(base.clone(), PathPartial::default()), EntryChange::Recreate, "a source that became a publisher");
    assert_eq!(change(PathPartial::default(), base.clone()), EntryChange::Recreate);
    for hot in [
        PathPartial { max_readers: Some(6), ..base.clone() },
        PathPartial { on_demand: Some(true), ..base.clone() },
        PathPartial { start_timeout: Some(Duration::from_secs(3)), ..base.clone() },
        PathPartial { close_after: Some(Duration::from_secs(60)), ..base.clone() },
        PathPartial { override_publisher: Some(false), ..base.clone() },
        PathPartial { fallback: Some(Secret::new("/other")), ..base.clone() },
        PathPartial { max_dynamic: Some(3), ..base.clone() },
    ] {
        assert_eq!(change(base.clone(), hot.clone()), EntryChange::HotUpdate, "{hot:?}");
    }
    for recreate in [
        PathPartial { use_absolute_timestamp: Some(true), ..base.clone() },
        PathPartial { source_fingerprint: Some(Secret::new("AB:CD")), ..base.clone() },
    ] {
        assert_eq!(change(base.clone(), recreate.clone()), EntryChange::Recreate, "{recreate:?}");
    }
}

#[test]
fn a_redirect_target_changes_in_place_and_a_publisher_becomes_a_redirect_in_place() {
    let redirect = |to: &str| PathPartial { source_redirect: Some(Secret::new(to)), ..source("redirect") };
    assert_eq!(change(redirect("/a"), redirect("/b")), EntryChange::HotUpdate);
    assert_eq!(change(PathPartial::default(), redirect("/b")), EntryChange::HotUpdate);
    assert_eq!(change(redirect("/a"), source("rtsp://h/x")), EntryChange::Recreate);
}

#[test]
fn the_capture_rules_recreate_what_they_gate() {
    let allowed = |hosts: &[&str]| PathPartial {
        allow_capture_in_host: Some(true),
        capture_hosts: Some(hosts.iter().map(|h| (*h).to_owned()).collect()),
        ..source("rtsp://cam/x")
    };
    assert_eq!(change(allowed(&["a.lan"]), allowed(&["a.lan"])), EntryChange::Unchanged);
    assert_eq!(change(allowed(&["a.lan"]), allowed(&["a.lan", "b.lan"])), EntryChange::Recreate);
    assert_eq!(change(source("rtsp://cam/x"), allowed(&["a.lan"])), EntryChange::Recreate);
}

#[test]
fn a_family_key_is_applied_in_place_unless_it_changes_how_the_source_is_made() {
    let hot = [
        ("record", Family::Record, FamilyValue::Bool(true)),
        ("forward", Family::Forward, FamilyValue::Strings(vec!["rtmp://x".to_owned()])),
        ("alwaysAvailable", Family::AlwaysAvailable, FamilyValue::Bool(true)),
        ("runOnReady", Family::Hooks, FamilyValue::Text("echo".to_owned())),
        ("readUser", Family::Auth, FamilyValue::Secret(Secret::new("u"))),
    ];
    for (key, family, value) in hot {
        let base = slot(key, family, FamilyValue::Bool(false));
        let new = slot(key, family, value);
        assert_eq!(change(base, new.clone()), EntryChange::HotUpdate, "{key}");
        assert_eq!(change(source("rtsp://h/x"), new), EntryChange::HotUpdate, "{key} added");
    }
    let recreate = [
        ("rtspTransport", Family::RtspSource, FamilyValue::Text("tcp".to_owned())),
        ("srtPublishPassphrase", Family::Publisher, FamilyValue::Secret(Secret::new("p"))),
        ("mpegtsUDPReadBufferSize", Family::MpegTs, FamilyValue::Size(1)),
        ("whepURL", Family::Whep, FamilyValue::Text("x".to_owned())),
        ("rpiCameraWidth", Family::RpiCamera, FamilyValue::Int(640)),
    ];
    for (key, family, value) in recreate {
        let base = slot(key, family, FamilyValue::Int(0));
        let new = slot(key, family, value);
        assert_eq!(change(base, new.clone()), EntryChange::Recreate, "{key}");
        assert_eq!(change(new, source("rtsp://h/x")), EntryChange::Recreate, "{key} removed");
    }
}

#[test]
fn added_and_removed_keys_ask_for_a_rematch() {
    let defaults = PathDefaults::default();
    let old = build(&defaults, &[("a", PathPartial::default()), ("b", PathPartial::default())]);
    let new = build(&defaults, &[("b", PathPartial::default()), ("c", PathPartial::default())]);
    let plan = PathTable::diff(&old, &new);
    assert_eq!(
        plan.entries,
        vec![
            ("a".to_owned(), EntryChange::Removed),
            ("b".to_owned(), EntryChange::Unchanged),
            ("c".to_owned(), EntryChange::Added)
        ]
    );
    assert!(plan.needs_rematch() && !plan.is_noop());
    assert_eq!(plan.change_of("a"), Some(EntryChange::Removed));
    assert_eq!(plan.change_of("zz"), None);
    assert_eq!((plan.count(EntryChange::Added), plan.count(EntryChange::Removed)), (1, 1));
    // An entry that only changed in place never asks for it.
    let hot =
        PathTable::diff(&one(source("rtsp://h/x")), &one(PathPartial { max_readers: Some(1), ..source("rtsp://h/x") }));
    assert!(!hot.needs_rematch() && !hot.is_noop());
}

#[test]
fn the_defaults_change_is_classified_like_an_entrys() {
    let with = |defaults: PathPartial| build(&PathDefaults::new(defaults), &[("a", PathPartial::default())]);
    let none = with(PathPartial::default());
    assert_eq!(PathTable::diff(&none, &with(PathPartial::default())).defaults, Change::Unchanged);
    let readers = with(PathPartial { max_readers: Some(2), ..PathPartial::default() });
    let plan = PathTable::diff(&none, &readers);
    assert_eq!(plan.defaults, Change::Hot);
    // The entry inherits the change, so it is classified too.
    assert_eq!(plan.change_of("a"), Some(EntryChange::HotUpdate));
    let stamp = with(PathPartial { use_absolute_timestamp: Some(true), ..PathPartial::default() });
    assert_eq!(PathTable::diff(&none, &stamp).defaults, Change::Recreate);
}

#[test]
fn a_pattern_entry_is_followed_by_its_key() {
    let t = |source_text: &str| {
        build(
            &PathDefaults::default(),
            &[("~^cam(\\d+)$", PathPartial { on_demand: Some(true), ..source(source_text) })],
        )
    };
    let plan = PathTable::diff(&t("rtsp://h/$G1"), &t("rtsp://h/ch$G1"));
    assert_eq!(plan.entries, vec![("~^cam(\\d+)$".to_owned(), EntryChange::Recreate)]);
}

#[test]
fn the_diff_is_linear_in_the_entries() {
    let defaults = PathDefaults::default();
    let entries = |hot: bool| -> Vec<(String, PathPartial)> {
        (0..crate::paths::MAX_ENTRIES)
            .map(|i| (format!("cam{i}"), PathPartial { max_readers: hot.then_some(1), ..PathPartial::default() }))
            .collect()
    };
    let old = PathTable::build(&defaults, &entries(false)).unwrap();
    let new = PathTable::build(&defaults, &entries(true)).unwrap();
    let started = std::time::Instant::now();
    let plan = PathTable::diff(&old, &new);
    assert_eq!(plan.count(EntryChange::HotUpdate), crate::paths::MAX_ENTRIES);
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}
