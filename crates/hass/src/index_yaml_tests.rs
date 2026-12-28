//! The cameras written in `configuration.yaml`, in the index: read with the
//! storage files, followed as they change, kept when a file is being edited.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::fs;
use std::path::Path;

use serde_json::json;

use super::tests::{home, storage, stream_of};
use super::*;

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

const CAM2: &str = "camera:\n  - platform: ffmpeg\n    name: Cam2\n    input: -i rtsp://10.0.0.7/cam2\n";

fn opened(files: &[(&str, &str)]) -> (tempfile::TempDir, Arc<HassIndex>) {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    let index = HassIndex::open(Some(dir.path()), &[]).unwrap();
    (dir, index)
}

#[test]
fn a_yaml_camera_is_found_beside_the_stored_ones_by_its_name_and_its_entity_id() {
    let (_dir, index) = opened(&[("configuration.yaml", CAM2)]);
    assert_eq!(index.cameras(), 2);
    for key in ["Cam2", "cam2", "camera.cam2"] {
        assert_eq!(stream_of(&index, key), "rtsp://10.0.0.7/cam2", "{key}");
    }
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.0.0.1/a");
}

#[test]
fn no_configuration_file_is_no_yaml_camera() {
    let (_dir, index) = opened(&[]);
    assert_eq!(index.cameras(), 1);
    assert!(matches!(index.lookup("Cam2"), Resolution::NotFound { .. }));
}

#[test]
fn a_change_of_the_root_file_is_followed_and_an_unchanged_one_costs_stats() {
    let (dir, index) = opened(&[("configuration.yaml", CAM2)]);
    assert_eq!(index.refresh_files(), Refresh::Unchanged);
    write(dir.path(), "configuration.yaml", &CAM2.replace("10.0.0.7/cam2", "10.0.0.99/moved"));
    assert_eq!(index.refresh_files(), Refresh::Updated(2));
    assert_eq!(stream_of(&index, "Cam2"), "rtsp://10.0.0.99/moved");
    assert_eq!(index.refresh_files(), Refresh::Unchanged);
}

#[test]
fn a_change_of_an_included_file_and_of_secrets_yaml_is_followed() {
    let (dir, index) = opened(&[
        ("configuration.yaml", "camera: !include cameras.yaml\n"),
        ("cameras.yaml", "- platform: ffmpeg\n  name: Cam2\n  input: !secret cam2\n"),
        ("secrets.yaml", "cam2: rtsp://u:pw@10.0.0.7/cam2\n"),
    ]);
    assert_eq!(stream_of(&index, "Cam2"), "rtsp://u:pw@10.0.0.7/cam2");
    write(dir.path(), "secrets.yaml", "cam2: rtsp://u:newpassword@10.0.0.7/cam2\n");
    assert_eq!(index.refresh_files(), Refresh::Updated(2));
    assert_eq!(stream_of(&index, "Cam2"), "rtsp://u:newpassword@10.0.0.7/cam2");
    write(dir.path(), "cameras.yaml", "- platform: ffmpeg\n  name: Renamed\n  input: !secret cam2\n");
    assert_eq!(index.refresh_files(), Refresh::Updated(2));
    assert!(matches!(index.lookup("Cam2"), Resolution::NotFound { .. }));
    assert_eq!(stream_of(&index, "camera.renamed"), "rtsp://u:newpassword@10.0.0.7/cam2");
}

#[test]
fn a_file_added_to_an_included_directory_is_found() {
    let (dir, index) = opened(&[
        ("configuration.yaml", "camera: !include_dir_merge_list cams\n"),
        ("cams/one.yaml", "- platform: ffmpeg\n  name: One\n  input: rtsp://h/1\n"),
    ]);
    assert_eq!(index.cameras(), 2);
    write(dir.path(), "cams/two.yaml", "- platform: ffmpeg\n  name: Two\n  input: rtsp://h/2\n");
    assert_eq!(index.refresh_files(), Refresh::Updated(3));
    assert_eq!(stream_of(&index, "Two"), "rtsp://h/2");
}

#[test]
fn an_include_that_appears_later_is_found() {
    let (dir, index) = opened(&[("configuration.yaml", "camera: !include later.yaml\n")]);
    assert_eq!(index.cameras(), 1);
    write(dir.path(), "later.yaml", "- platform: ffmpeg\n  name: Late\n  input: rtsp://h/late\n");
    assert_eq!(index.refresh_files(), Refresh::Updated(2));
    assert_eq!(stream_of(&index, "Late"), "rtsp://h/late");
}

#[test]
fn a_yaml_file_being_edited_keeps_the_yaml_cameras_and_the_storage_ones_still_follow() {
    let (dir, index) = opened(&[("configuration.yaml", CAM2)]);
    write(dir.path(), "configuration.yaml", "camera: [unclosed\n");
    assert_eq!(index.refresh_files(), Refresh::Updated(2), "the storage reading goes on");
    assert_eq!(stream_of(&index, "Cam2"), "rtsp://10.0.0.7/cam2", "the last good YAML cameras are kept");
    home(dir.path(), "Hall", "rtsp://10.0.0.50/changed");
    assert_eq!(index.refresh_files(), Refresh::Updated(2));
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.0.0.50/changed");
    assert_eq!(stream_of(&index, "Cam2"), "rtsp://10.0.0.7/cam2");
    assert_eq!(index.refresh_files(), Refresh::Unchanged, "a file that stays broken is not read again and again");
    write(dir.path(), "configuration.yaml", &CAM2.replace("10.0.0.7/cam2", "10.0.0.8/fixed"));
    assert_eq!(index.refresh_files(), Refresh::Updated(2));
    assert_eq!(stream_of(&index, "Cam2"), "rtsp://10.0.0.8/fixed");
}

#[test]
fn a_yaml_that_never_parsed_costs_only_its_own_cameras() {
    let (_dir, index) = opened(&[("configuration.yaml", "camera: [unclosed\n")]);
    assert!(index.loaded());
    assert_eq!(stream_of(&index, "Hall"), "rtsp://10.0.0.1/a");
    assert!(matches!(index.lookup("Cam2"), Resolution::NotFound { .. }));
}

#[test]
fn a_deleted_root_file_keeps_the_yaml_cameras_and_a_restored_one_replaces_them() {
    let (dir, index) = opened(&[("configuration.yaml", CAM2)]);
    fs::remove_file(dir.path().join("configuration.yaml")).unwrap();
    index.refresh_files();
    assert_eq!(stream_of(&index, "Cam2"), "rtsp://10.0.0.7/cam2");
    assert_eq!(index.refresh_files(), Refresh::Unchanged);
    write(dir.path(), "configuration.yaml", &CAM2.replace("Cam2", "Other"));
    assert_eq!(index.refresh_files(), Refresh::Updated(2));
    assert!(matches!(index.lookup("Cam2"), Resolution::NotFound { .. }));
    assert_eq!(stream_of(&index, "Other"), "rtsp://10.0.0.7/cam2");
}

#[test]
fn a_yaml_camera_with_a_unique_id_takes_the_entity_id_the_registry_gave_it() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    let entities = json!([
        {"entity_id": "camera.hall", "platform": "generic", "config_entry_id": "e1", "device_id": "d1"},
        {"entity_id": "camera.porch_cam", "platform": "ffmpeg", "unique_id": "u1", "name": "Porch"}
    ]);
    storage(dir.path(), "core.entity_registry", "core.entity_registry", "entities", entities);
    write(dir.path(), "configuration.yaml", &CAM2.replace("name: Cam2", "name: Cam2\n    unique_id: u1"));
    let index = HassIndex::open(Some(dir.path()), &[]).unwrap();
    for key in ["camera.porch_cam", "Porch", "u1", "Cam2"] {
        assert_eq!(stream_of(&index, key), "rtsp://10.0.0.7/cam2", "{key}");
    }
    assert!(
        matches!(index.lookup("camera.cam2"), Resolution::NotFound { .. }),
        "the registry's id replaces the made one"
    );
}

#[test]
fn a_yaml_camera_and_a_stored_one_of_one_name_are_ambiguous_not_silently_one_of_them() {
    let (_dir, index) = opened(&[("configuration.yaml", &CAM2.replace("Cam2", "Hall"))]);
    assert!(matches!(index.lookup("Hall"), Resolution::Ambiguous(_)));
    assert_eq!(stream_of(&index, "camera.hall"), "rtsp://10.0.0.1/a", "the registry's entity id is the stored one's");
    assert_eq!(
        stream_of(&index, "camera.hall_2"),
        "rtsp://10.0.0.7/cam2",
        "the next free id, as Home Assistant gives it"
    );
}

#[test]
fn the_password_of_a_yaml_camera_is_in_no_debug_text() {
    let (_dir, index) = opened(&[
        ("configuration.yaml", "camera:\n  - platform: ffmpeg\n    name: Cam2\n    input: !secret url\n"),
        ("secrets.yaml", "url: rtsp://user:hunter2@10.0.0.7/x\n"),
    ]);
    let shown = format!("{index:?} {:?}", index.lookup("Cam2"));
    assert!(!shown.contains("hunter2"), "{shown}");
    assert_eq!(stream_of(&index, "Cam2"), "rtsp://user:hunter2@10.0.0.7/x");
}

#[test]
fn a_secret_that_is_not_defined_leaves_a_camera_that_says_so_not_one_with_an_empty_address() {
    let (_dir, index) = opened(&[(
        "configuration.yaml",
        "camera:\n  - platform: ffmpeg\n    name: Cam2\n    input: !secret missing\n",
    )]);
    assert!(matches!(index.lookup("Cam2"), Resolution::Unsupported(_)), "{:?}", index.lookup("Cam2"));
}

#[test]
fn a_symlink_out_of_the_directory_is_not_followed() {
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "cams.yaml", "- platform: ffmpeg\n  name: Stolen\n  input: rtsp://h/stolen\n");
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), "Hall", "rtsp://10.0.0.1/a");
    write(dir.path(), "configuration.yaml", "camera: !include cams.yaml\n");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path().join("cams.yaml"), dir.path().join("cams.yaml")).unwrap();
        let index = HassIndex::open(Some(dir.path()), &[]).unwrap();
        assert!(matches!(index.lookup("Stolen"), Resolution::NotFound { .. }));
    }
    #[cfg(not(unix))]
    {
        // Windows needs a privilege for a link: the Unix jobs run this case.
        let _ = dir;
    }
}
