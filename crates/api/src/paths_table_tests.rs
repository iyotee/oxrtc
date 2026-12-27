use super::*;
use crate::config::{PATH_KEYS, path_builtin};

fn entry(pairs: &[(&str, PathValue)]) -> PathPartial {
    let mut e = PathPartial::default();
    for (key, value) in pairs {
        e.set(key, value.clone());
    }
    e
}

fn text(s: &str) -> PathValue {
    PathValue::Text(s.to_owned())
}

fn cameras() -> PathsSection {
    let mut section = PathsSection::default();
    section.defaults.set("sourceOnDemand", PathValue::Bool(true));
    section.entries.push(("cam1".to_owned(), entry(&[("source", text("rtsp://127.0.0.1:9/one"))])));
    section.entries.push((
        "~^cam(\\d+)$".to_owned(),
        entry(&[("source", text("rtsp://127.0.0.1:9/camera/$G1")), ("maxReaders", PathValue::Int(3))]),
    ));
    section.entries.push(("all_others".to_owned(), entry(&[("source", text("publisher"))])));
    section
}

#[test]
fn the_table_selects_as_the_file_orders_it() {
    let table = core_table(&cameras()).unwrap();
    let exact = table.find("cam1").unwrap();
    assert_eq!(exact.entry().text(), "cam1");
    assert!(exact.captures().is_empty());
    let pattern = table.find("cam7").unwrap();
    assert_eq!(pattern.entry().text(), "~^cam(\\d+)$");
    assert_eq!(pattern.captures(), ["7"]);
    assert_eq!(pattern.conf().max_readers, 3);
    assert_eq!(pattern.conf().on_demand, Some(true), "the defaults' sourceOnDemand reaches the entry");
    assert_eq!(table.find("other").unwrap().entry().text(), "all_others");
}

#[test]
fn a_credential_in_a_source_or_a_hook_is_never_printed() {
    let mut section = PathsSection::default();
    section.entries.push((
        "cam".to_owned(),
        entry(&[
            ("source", text("rtsp://admin:hunter2@127.0.0.1:9/x")),
            ("runOnReady", text("notify --token hunter2")),
            ("srtReadPassphrase", text("hunter2hunter2")),
        ]),
    ));
    let table = core_table(&section).unwrap();
    let shown = format!("{table:?}");
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(table.find("cam").unwrap().conf().slot_is_set("runOnReady"));
}

#[test]
fn the_inverted_key_gives_override_publisher_unless_the_new_one_is_there() {
    let old = entry(&[("disablePublisherOverride", PathValue::Bool(true))]);
    assert_eq!(core_partial(&old).override_publisher, Some(false));
    let both =
        entry(&[("disablePublisherOverride", PathValue::Bool(true)), ("overridePublisher", PathValue::Bool(true))]);
    assert_eq!(core_partial(&both).override_publisher, Some(true));
}

#[test]
fn every_key_of_the_file_is_a_field_or_a_slot_and_none_is_lost() {
    let mut all = PathPartial::default();
    for spec in PATH_KEYS {
        all.set(spec.name, path_builtin(spec));
    }
    let partial = core_partial(&all);
    for spec in PATH_KEYS {
        if !is_typed(spec.name) {
            assert!(partial.slots.contains_key(spec.name), "{} is neither a field nor a slot", spec.name);
        }
    }
    assert_eq!(partial.slots.len(), PATH_KEYS.iter().filter(|spec| !is_typed(spec.name)).count());
}

#[test]
fn the_cache_builds_once_per_version_of_the_section() {
    let cache = TableCache::default();
    let mut section = cameras();
    let first = cache.table(&section).unwrap();
    assert!(Arc::ptr_eq(&first, &cache.table(&section).unwrap()));
    section.entries.push(("cam2".to_owned(), entry(&[("source", text("rtsp://127.0.0.1:9/two"))])));
    let second = cache.table(&section).unwrap();
    assert!(!Arc::ptr_eq(&first, &second));
    assert!(second.find("cam2").is_ok());
}

#[test]
fn a_section_the_core_refuses_says_why_without_a_value() {
    let mut section = PathsSection::default();
    section.entries.push((
        "~^(a)$".to_owned(),
        entry(&[("source", text("rtsp://u:hunter2@127.0.0.1:9/$G2")), ("sourceOnDemand", PathValue::Bool(true))]),
    ));
    let why = core_table(&section).unwrap_err();
    assert!(!why.contains("hunter2"), "{why}");
}
