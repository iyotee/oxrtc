//! The envelope reader and its bounds.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;
use std::time::Duration;

use super::*;
use crate::files::storage::read_records;

/// A storage file of `key` with `records` (JSON text of the records) in `array`.
fn envelope(key: &str, array: &str, records: &str) -> Vec<u8> {
    format!(r#"{{"version":1,"minor_version":5,"key":"{key}","data":{{"{array}":[{records}]}}}}"#).into_bytes()
}

fn entry(id: &str, domain: &str) -> String {
    format!(r#"{{"entry_id":"{id}","domain":"{domain}","title":"t","data":{{}},"options":{{}}}}"#)
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxrtc-hass-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join(".storage")).unwrap();
    dir
}

#[test]
fn the_real_config_entries_are_read() {
    let bytes = include_bytes!("../../tests/fixtures/real/core.config_entries");
    let entries = read_config_entries(bytes).unwrap();
    assert_eq!(entries.items.len(), 9);
    assert_eq!((entries.skipped, entries.truncated, entries.version), (0, false, Some(1)));
    let generic = entries.items.iter().find(|e| e.domain == "generic").unwrap();
    assert_eq!(generic.title, "127_0_0_1");
    assert_eq!(generic.text("stream_source"), Some("rtsp://127.0.0.1:44702/cam1"));
    assert_eq!(generic.advanced_text("rtsp_transport"), Some("tcp"));
    assert_eq!(generic.advanced_flag("verify_ssl"), Some(false));
}

#[test]
fn the_real_registries_are_read_and_only_cameras_are_kept() {
    let entities = read_entities(include_bytes!("../../tests/fixtures/real/core.entity_registry")).unwrap();
    assert_eq!(entities.items.len(), 1);
    let camera = &entities.items[0];
    assert_eq!((camera.entity_id.as_str(), camera.platform.as_deref()), ("camera.127_0_0_1", Some("generic")));
    assert_eq!(camera.original_name.as_deref(), Some("127_0_0_1"));
    let devices = read_devices(include_bytes!("../../tests/fixtures/real/core.device_registry")).unwrap();
    assert!(!devices.items.is_empty());
}

#[test]
fn a_file_of_another_key_is_refused() {
    let bytes = envelope("core.entity_registry", "entries", "");
    assert_eq!(read_config_entries(&bytes), Err(FileError::NotStorage { file: "core.config_entries" }));
    assert_eq!(read_config_entries(b"[1,2]"), Err(FileError::NotStorage { file: "core.config_entries" }));
    assert_eq!(
        read_config_entries(br#"{"key":"core.config_entries"}"#),
        Err(FileError::NotStorage { file: "core.config_entries" })
    );
}

#[test]
fn a_missing_array_is_an_empty_list_and_a_non_array_is_refused() {
    let none = br#"{"version":1,"key":"core.config_entries","data":{"other":[1]}}"#;
    assert!(read_config_entries(none).unwrap().items.is_empty());
    let bad = br#"{"version":1,"key":"core.config_entries","data":{"entries":{"a":1}}}"#;
    assert_eq!(read_config_entries(bad), Err(FileError::NotStorage { file: "core.config_entries" }));
}

#[test]
fn an_error_never_holds_a_byte_of_the_file() {
    for hostile in [
        br#"{"key":"core.config_entries","data":{"entries":[{"entry_id":"hunter2-secret"#.as_slice(),
        br#"{"version":"hunter2-secret","key":"core.config_entries"}"#.as_slice(),
        b"\xff\xfehunter2-secret".as_slice(),
    ] {
        let error = read_config_entries(hostile).unwrap_err();
        assert!(!format!("{error} {error:?}").contains("hunter2"), "{error:?}");
    }
}

#[test]
fn a_half_written_file_is_not_json_with_a_position() {
    let whole = envelope("core.config_entries", "entries", &entry("a", "generic"));
    let half = &whole[..whole.len() / 2];
    assert!(matches!(read_config_entries(half), Err(FileError::NotJson { line: 1, .. })));
}

#[test]
fn nesting_over_the_limit_is_refused_before_anything_is_built() {
    let deep =
        format!(r#"{{"key":"core.config_entries","data":{{"entries":[{}1{}]}}}}"#, "[".repeat(40), "]".repeat(40));
    assert_eq!(read_config_entries(deep.as_bytes()), Err(FileError::TooDeep { file: "core.config_entries" }));
    let fine = format!(
        r#"{{"key":"core.config_entries","data":{{"entries":[{{"entry_id":"a","domain":"d","data":{}1{}}}]}}}}"#,
        "[".repeat(20),
        "]".repeat(20)
    );
    assert_eq!(read_config_entries(fine.as_bytes()).unwrap().items.len(), 1);
}

#[test]
fn a_file_over_the_size_limit_is_refused() {
    let big = vec![b' '; MAX_FILE_BYTES + 1];
    assert_eq!(read_config_entries(&big), Err(FileError::TooLarge { file: "core.config_entries" }));
}

#[test]
fn an_unknown_version_is_read_on() {
    let bytes = br#"{"version":7,"minor_version":1,"key":"core.config_entries","data":{"entries":[{"entry_id":"a","domain":"generic"}]}}"#;
    let read = read_config_entries(bytes).unwrap();
    assert_eq!((read.items.len(), read.version), (1, Some(7)));
}

#[test]
fn a_bad_or_oversized_record_costs_only_itself() {
    let huge = format!(r#"{{"entry_id":"big","domain":"generic","title":"{}"}}"#, "x".repeat(MAX_RECORD_BYTES));
    let records =
        [entry("a", "generic"), r#"{"domain":"no-id"}"#.to_owned(), "7".to_owned(), huge, entry("b", "mjpeg")]
            .join(",");
    let read = read_config_entries(&envelope("core.config_entries", "entries", &records)).unwrap();
    assert_eq!(read.items.iter().map(|e| e.entry_id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(read.skipped, 3);
}

#[test]
fn fields_of_the_wrong_type_are_no_value_not_a_lost_entry() {
    let record =
        r#"{"entry_id":"a","domain":"generic","title":7,"data":[1],"options":"x","source":false,"disabled_by":3}"#;
    let read = read_config_entries(&envelope("core.config_entries", "entries", record)).unwrap();
    let entry = &read.items[0];
    assert_eq!((entry.title.as_str(), entry.source.as_deref(), entry.disabled_by.as_deref()), ("", None, None));
    assert!(entry.data.is_empty() && entry.options.is_empty());
}

#[test]
fn only_as_many_cameras_as_the_limit_are_kept() {
    let mut records: Vec<String> =
        (0..MAX_CAMERA_ENTITIES + 3).map(|i| format!(r#"{{"entity_id":"camera.c{i}"}}"#)).collect();
    // The other entities of a large home are looked at, not kept, not counted.
    records.extend((0..100).map(|i| format!(r#"{{"entity_id":"light.l{i}"}}"#)));
    let read = read_entities(&envelope("core.entity_registry", "entities", &records.join(","))).unwrap();
    assert_eq!(read.items.len(), MAX_CAMERA_ENTITIES);
    assert!(read.truncated);
    let just = read_entities(&envelope(
        "core.entity_registry",
        "entities",
        r#"{"entity_id":"camera.a"},{"entity_id":"light.a"}"#,
    ))
    .unwrap();
    assert!(!just.truncated);
}

#[test]
fn the_config_entries_are_capped() {
    let records: Vec<String> = (0..MAX_ENTRIES + 2).map(|i| entry(&format!("e{i}"), "generic")).collect();
    let read = read_config_entries(&envelope("core.config_entries", "entries", &records.join(","))).unwrap();
    assert_eq!(read.items.len(), MAX_ENTRIES);
    assert!(read.truncated);
}

#[test]
fn read_records_keeps_what_the_filter_accepts() {
    let records = [entry("a", "generic"), entry("b", "mjpeg")].join(",");
    let read = read_records(
        StorageFile::ConfigEntries,
        &envelope("core.config_entries", "entries", &records),
        |e: &ConfigEntry| e.domain == "mjpeg",
        10,
    )
    .unwrap();
    assert_eq!(read.items.len(), 1);
}

#[test]
fn only_three_files_can_be_named() {
    let dir = std::path::Path::new("/ha");
    let names: Vec<_> = [StorageFile::ConfigEntries, StorageFile::EntityRegistry, StorageFile::DeviceRegistry]
        .iter()
        .map(|f| f.path(dir).to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(
        names,
        ["/ha/.storage/core.config_entries", "/ha/.storage/core.entity_registry", "/ha/.storage/core.device_registry"]
    );
}

#[test]
fn a_file_is_read_from_disk_and_a_missing_one_says_so() {
    let dir = temp_dir("read");
    assert_eq!(
        read_file(StorageFile::ConfigEntries, &dir, Duration::ZERO),
        Err(FileError::Io { file: "core.config_entries", kind: std::io::ErrorKind::NotFound })
    );
    let whole = envelope("core.config_entries", "entries", &entry("a", "generic"));
    std::fs::write(StorageFile::ConfigEntries.path(&dir), &whole).unwrap();
    assert_eq!(read_file(StorageFile::ConfigEntries, &dir, Duration::ZERO).unwrap(), whole);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_replaced_while_it_is_read_is_read_again_once() {
    let dir = temp_dir("retry");
    let path = StorageFile::ConfigEntries.path(&dir);
    let whole = envelope("core.config_entries", "entries", &entry("a", "generic"));
    std::fs::write(&path, &whole[..whole.len() / 2]).unwrap();
    let (writer_path, writer_bytes) = (path.clone(), whole.clone());
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(40));
        std::fs::write(writer_path, writer_bytes).unwrap();
    });
    let read = read_file(StorageFile::ConfigEntries, &dir, Duration::from_millis(400)).unwrap();
    writer.join().unwrap();
    assert_eq!(read, whole);
    // A file that stays broken is given back after the one retry, not looped on.
    std::fs::write(&path, &whole[..whole.len() / 2]).unwrap();
    let broken = read_file(StorageFile::ConfigEntries, &dir, Duration::from_millis(5)).unwrap();
    assert!(read_config_entries(&broken).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_over_the_limit_on_disk_is_refused_without_being_kept() {
    let dir = temp_dir("big");
    let file = std::fs::File::create(StorageFile::EntityRegistry.path(&dir)).unwrap();
    file.set_len(MAX_FILE_BYTES as u64 + 1).unwrap();
    drop(file);
    assert_eq!(
        read_file(StorageFile::EntityRegistry, &dir, Duration::ZERO),
        Err(FileError::TooLarge { file: "core.entity_registry" })
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
