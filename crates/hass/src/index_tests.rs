//! The index against real files in a directory: followed as they change, the
//! last good reading kept when one is deleted, half written or damaged.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::*;

pub(super) fn storage(dir: &Path, name: &str, key: &str, array: &str, items: Value) {
    let text = json!({"version": 1, "minor_version": 1, "key": key, "data": {array: items}}).to_string();
    fs::create_dir_all(dir.join(".storage")).unwrap();
    fs::write(dir.join(".storage").join(name), text).unwrap();
}

/// A home with one generic camera titled `title`, whose stream is `stream`.
pub(super) fn home(dir: &Path, title: &str, stream: &str) {
    let entry = json!({"entry_id": "e1", "domain": "generic", "title": title, "data": {}, "options": {"stream_source": stream}});
    storage(dir, "core.config_entries", "core.config_entries", "entries", json!([entry]));
    let entity = json!({"entity_id": "camera.hall", "platform": "generic", "config_entry_id": "e1", "device_id": "d1"});
    storage(dir, "core.entity_registry", "core.entity_registry", "entities", json!([entity]));
    let device = json!({"id": "d1", "name": "Hall device", "name_by_user": "The hall"});
    storage(dir, "core.device_registry", "core.device_registry", "devices", json!([device]));
}

pub(super) fn stream_of(index: &HassIndex, key: &str) -> String {
    match index.lookup(key) {
        Resolution::Found(found) => found.spec.expose().to_owned(),
        other => format!("{other:?}"),
    }
}

#[test]
fn the_files_are_read_at_open_and_a_device_name_is_a_key() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    let index = HassIndex::open(Some(dir.path()), &[]).unwrap();
    assert!(index.loaded());
    assert_eq!(index.cameras(), 1);
    for key in ["Hall", "camera.hall", "The hall", "e1"] {
        assert_eq!(stream_of(&index, key), "rtsp://10.0.0.1/a", "{key}");
    }
}

#[test]
fn a_changed_file_is_followed_at_the_next_refresh_and_an_unchanged_one_costs_a_stat() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    let index = HassIndex::open(Some(dir.path()), &[]).unwrap();
    assert_eq!(index.refresh_files(), Refresh::Unchanged);
    home(dir.path(), "Hall", "rtsp://10.0.0.99/another");
    assert_eq!(index.refresh_files(), Refresh::Updated(1));
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.0.0.99/another");
    assert_eq!(index.refresh_files(), Refresh::Unchanged);
}

#[test]
fn a_deleted_file_keeps_the_last_reading_and_a_restored_one_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    let index = HassIndex::open(Some(dir.path()), &[]).unwrap();
    fs::remove_file(StorageFile::EntityRegistry.path(dir.path())).unwrap();
    assert_eq!(index.refresh_files(), Refresh::Kept);
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.0.0.1/a");
    // Still gone: nothing is tried again until a file moves.
    assert_eq!(index.refresh_files(), Refresh::Unchanged);
    home(dir.path(), "Hall", "rtsp://10.0.0.2/b");
    assert_eq!(index.refresh_files(), Refresh::Updated(1));
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.0.0.2/b");
}

#[test]
fn a_half_written_or_damaged_file_keeps_the_last_reading() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    let index = HassIndex::open(Some(dir.path()), &[]).unwrap();
    let path = StorageFile::ConfigEntries.path(dir.path());
    let good = fs::read(&path).unwrap();
    fs::write(&path, &good[..good.len() / 2]).unwrap();
    assert_eq!(index.refresh_files(), Refresh::Kept);
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.0.0.1/a");
    fs::write(&path, [0u8; 64]).unwrap();
    assert_eq!(index.refresh_files(), Refresh::Kept);
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.0.0.1/a");
}

#[test]
fn a_missing_device_registry_costs_only_its_names() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    fs::remove_file(StorageFile::DeviceRegistry.path(dir.path())).unwrap();
    let index = HassIndex::open(Some(dir.path()), &[]).unwrap();
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.0.0.1/a");
    assert!(matches!(index.lookup("The hall"), Resolution::NotFound { .. }));
}

#[test]
fn files_that_were_never_readable_say_why_and_a_later_reading_fixes_it() {
    let dir = tempfile::tempdir().unwrap();
    let index = HassIndex::open(Some(dir.path()), &[]).unwrap();
    assert!(!index.loaded());
    let Resolution::Unavailable(why) = index.lookup("Hall") else { panic!("not unavailable") };
    assert!(why.contains("core.config_entries"), "{why}");
    assert!(!why.contains(&dir.path().to_string_lossy().to_string()), "no path in the message: {why}");
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    assert_eq!(index.refresh_files(), Refresh::Updated(1));
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.0.0.1/a");
}

#[test]
fn the_operator_s_own_table_is_searched_first() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    let manual =
        [("Hall".to_owned(), "rtsp://10.9.9.9/mine".to_owned()), ("Porch".to_owned(), "rtsp://10.8.8.8/p".to_owned())];
    let index = HassIndex::open(Some(dir.path()), &manual).unwrap();
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.9.9.9/mine");
    assert_eq!(stream_of(&index, "porch"), "rtsp://10.8.8.8/p");
    assert_eq!(stream_of(&index, "camera.hall"), "rtsp://10.0.0.1/a");
    // Without any file, the table still answers.
    let empty = tempfile::tempdir().unwrap();
    let alone = HassIndex::open(Some(empty.path()), &manual).unwrap();
    assert_eq!(stream_of(&alone, "Porch"), "rtsp://10.8.8.8/p");
}

#[test]
fn a_bad_manual_table_is_refused_naming_its_key() {
    let dir = tempfile::tempdir().unwrap();
    let open = |manual: &[(&str, &str)]| {
        let manual: Vec<(String, String)> = manual.iter().map(|(n, s)| ((*n).to_owned(), (*s).to_owned())).collect();
        HassIndex::open(Some(dir.path()), &manual).map(|_| ()).unwrap_err()
    };
    assert!(open(&[("A", "not a source")]).starts_with("hass.entities.A:"));
    assert!(open(&[("A", "hass:camera.a")]).contains("hass.entities.A"));
    assert!(open(&[("A", "rtsp://a/b"), ("A", "rtsp://c/d")]).contains("named twice"));
    let both = open(&[("A", "rtsp://x:hunter2@a/b"), ("A", "rtsp://c/d")]);
    assert!(!both.contains("hunter2"));
}

#[test]
fn two_manual_names_differing_in_case_are_refused_for_a_loose_key_only() {
    let dir = tempfile::tempdir().unwrap();
    let manual = [("Porch".to_owned(), "rtsp://a/1".to_owned()), ("PORCH".to_owned(), "rtsp://a/2".to_owned())];
    let index = HassIndex::open(Some(dir.path()), &manual).unwrap();
    assert_eq!(stream_of(&index, "Porch"), "rtsp://a/1");
    assert_eq!(stream_of(&index, "PORCH"), "rtsp://a/2");
    assert!(matches!(index.lookup("porch"), Resolution::Ambiguous(_)));
}

#[test]
fn a_table_without_a_directory_resolves_its_names_and_only_those() {
    let manual = [("Porch".to_owned(), "rtsp://a/1".to_owned())];
    let index = HassIndex::open(None, &manual).unwrap();
    assert_eq!(index.refresh_files(), Refresh::Unchanged);
    assert_eq!(stream_of(&index, "porch"), "rtsp://a/1");
    assert!(matches!(index.lookup("Hall"), Resolution::NotFound { .. }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_background_task_follows_the_files_and_ends_with_the_index() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    let index = HassIndex::open(Some(dir.path()), &[]).unwrap();
    let task = index.follow(Duration::from_millis(20)).unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.77/live-change");
    let mut seen = false;
    for _ in 0..100 {
        if stream_of(&index, "Hall") == "rtsp://10.0.0.77/live-change" {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(seen, "the task never read the new file");
    drop(index);
    tokio::time::timeout(Duration::from_secs(5), task).await.expect("the task outlived the index").unwrap();
}
