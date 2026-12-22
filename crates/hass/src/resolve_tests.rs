//! The key order, the refusal of an ambiguous key, near names and the options
//! carried to the resolved address.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;
use crate::files::{ConfigEntry, Entity, candidates};

fn entry(id: &str, title: &str, stream: &str) -> ConfigEntry {
    serde_json::from_value(json!({
        "entry_id": id, "domain": "generic", "title": title,
        "data": {}, "options": {"stream_source": stream}
    }))
    .unwrap()
}

fn entity(id: &str, entry: &str, extra: Value) -> Entity {
    let mut value = json!({"entity_id": id, "platform": "generic", "config_entry_id": entry});
    value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    serde_json::from_value(value).unwrap()
}

/// Hall (camera.hall, "Front hall"), Garden (camera.garden), and a second
/// entry also titled Hall (camera.hall_2).
fn table() -> Table {
    let entries = [
        entry("e1", "Hall", "rtsp://u:secret@10.0.0.1/hall"),
        entry("e2", "Garden", "rtsp://10.0.0.2/garden"),
        entry("e3", "Hall", "rtsp://10.0.0.3/hall2"),
    ];
    let entities = [
        entity(
            "camera.hall",
            "e1",
            json!({"name": "Front hall", "original_name": "Hall cam", "unique_id": "uid-hall"}),
        ),
        entity("camera.garden", "e2", json!({"unique_id": "uid-garden"})),
        entity("camera.hall_2", "e3", json!({})),
    ];
    Table::build(candidates(&entries, &entities, &[]))
}

fn spec_of(resolution: &Resolution) -> String {
    match resolution {
        Resolution::Found(found) => found.spec.expose().to_owned(),
        other => panic!("not found: {other:?}"),
    }
}

#[test]
fn every_key_of_a_camera_finds_it() {
    let table = table();
    for key in ["camera.garden", "Garden", "uid-garden", "e2"] {
        assert_eq!(spec_of(&table.lookup(key)), "rtsp://10.0.0.2/garden", "{key}");
    }
    for key in ["camera.hall", "Front hall", "Hall cam", "uid-hall", "e1"] {
        assert_eq!(spec_of(&table.lookup(key)), "rtsp://u:secret@10.0.0.1/hall", "{key}");
    }
}

#[test]
fn case_is_ignored_only_after_the_exact_key_found_nothing() {
    let table = table();
    assert_eq!(spec_of(&table.lookup("garden")), "rtsp://10.0.0.2/garden");
    assert_eq!(spec_of(&table.lookup("FRONT HALL")), "rtsp://u:secret@10.0.0.1/hall");
    assert_eq!(spec_of(&table.lookup("  Garden ")), "rtsp://10.0.0.2/garden");
}

#[test]
fn a_title_two_entries_share_is_refused_naming_both_where_go2rtc_takes_the_last() {
    let table = table();
    let Resolution::Ambiguous(text) = table.lookup("Hall") else { panic!("not ambiguous") };
    assert_eq!(text, "ambiguous: camera.hall (Hall) and camera.hall_2 (Hall); use the entity id");
    // The entity id is the way out.
    assert_eq!(spec_of(&table.lookup("camera.hall_2")), "rtsp://10.0.0.3/hall2");
    // Folded, the same two entries.
    assert!(matches!(table.lookup("hall"), Resolution::Ambiguous(_)));
}

#[test]
fn two_names_of_one_camera_are_not_an_ambiguity() {
    let entries = [entry("e1", "Same", "rtsp://10.0.0.1/s")];
    let entities = [entity("camera.same", "e1", json!({"name": "Same", "original_name": "same"}))];
    let table = Table::build(candidates(&entries, &entities, &[]));
    assert_eq!(spec_of(&table.lookup("Same")), "rtsp://10.0.0.1/s");
}

#[test]
fn a_disabled_entity_has_no_name_but_its_entry_keeps_the_title() {
    let entries = [entry("e1", "Porch", "rtsp://10.0.0.1/s"), entry("e2", "Yard", "rtsp://10.0.0.2/s")];
    let entities = [
        entity("camera.porch", "e1", json!({})),
        entity("camera.old_name", "e1", json!({"name": "Old", "disabled_by": "user"})),
        entity("camera.yard", "e2", json!({})),
    ];
    let table = Table::build(candidates(&entries, &entities, &[]));
    assert!(matches!(table.lookup("camera.old_name"), Resolution::NotFound { .. }));
    assert!(matches!(table.lookup("Old"), Resolution::NotFound { .. }));
    assert_eq!(spec_of(&table.lookup("Porch")), "rtsp://10.0.0.1/s");
}

#[test]
fn a_camera_the_files_cannot_serve_says_what_it_needs() {
    let entries = [
        entry("e1", "Tpl", "rtsp://{{ states('sensor.ip') }}/s"),
        serde_json::from_value(json!({"entry_id": "e2", "domain": "reolink", "title": "Reo"})).unwrap(),
    ];
    let entities = [entity("camera.tpl", "e1", json!({})), entity("camera.reo", "e2", json!({}))];
    let table = Table::build(candidates(&entries, &entities, &[]));
    assert!(matches!(
        table.lookup("Tpl"),
        Resolution::NeedsLive { entity_id: Some(id), .. } if id == "camera.tpl"
    ));
    assert!(matches!(table.lookup("camera.reo"), Resolution::NeedsLive { .. }));
}

#[test]
fn a_miss_offers_up_to_five_near_names() {
    let table = table();
    let Resolution::NotFound { near } = table.lookup("Gardn") else { panic!("found") };
    assert_eq!(near, vec!["Garden".to_owned()]);
    let Resolution::NotFound { near } = table.lookup("hal") else { panic!("found") };
    assert!(near.contains(&"Hall".to_owned()) && near.len() <= MAX_NEAR, "{near:?}");
    let Resolution::NotFound { near } = table.lookup("zzzzzzzzzzzz") else { panic!("found") };
    assert!(near.is_empty());
    let many: Vec<ConfigEntry> = (0..20).map(|i| entry(&format!("e{i}"), &format!("Cam {i}"), "rtsp://a/b")).collect();
    let big = Table::build(candidates(&many, &[], &[]));
    let Resolution::NotFound { near } = big.lookup("cam") else { panic!("found") };
    assert_eq!(near.len(), MAX_NEAR);
}

#[test]
fn an_empty_or_enormous_key_names_nothing() {
    let table = table();
    assert!(matches!(table.lookup(""), Resolution::NotFound { .. }));
    assert!(matches!(table.lookup("   "), Resolution::NotFound { .. }));
    assert!(matches!(table.lookup(&"x".repeat(MAX_KEY_CHARS + 1)), Resolution::NotFound { .. }));
}

#[test]
fn the_table_is_bounded_in_keys() {
    let many: Vec<ConfigEntry> =
        (0..9000).map(|i| entry(&format!("e{i}"), &format!("Cam {i}"), "rtsp://a/b")).collect();
    let big = Table::build(candidates(&many, &[], &[]));
    assert!(big.dropped > 0);
    // The first cameras still resolve.
    assert!(matches!(big.lookup("Cam 0"), Resolution::Found(_)));
}

#[test]
fn what_the_resolution_prints_never_holds_the_password() {
    let table = table();
    let shown =
        format!("{:?}", table.lookup("Garden")) + &format!("{:?}", table.lookup("camera.hall")) + &format!("{table:?}");
    assert!(!shown.contains("secret"), "{shown}");
}

#[test]
fn the_options_of_the_hass_source_reach_the_address_and_replace_the_files_own() {
    let hass = SourceSpec::parse("hass:Hall#timeout=20#mode=hls#live#insecure#interval=250#video").unwrap();
    let extra = carried(&hass);
    assert_eq!(
        extra,
        vec![
            ("timeout".to_owned(), "20".to_owned()),
            ("interval".to_owned(), "250".to_owned()),
            ("video".to_owned(), String::new()),
        ]
    );
    let file = SourceSpec::parse("http://u:p@10.0.0.1/s.jpg#interval=500#transport=tcp").unwrap();
    let merged = with_options(&file, &extra).unwrap();
    assert_eq!(merged.expose(), "http://u:p@10.0.0.1/s.jpg#transport=tcp#timeout=20#interval=250#video");
    assert_eq!(merged.fragment("interval"), Some("250"));
    assert_eq!(with_options(&file, &[]).unwrap().expose(), file.expose());
}

proptest! {
    /// A key never resolves to a camera that has no key equal to it (ignoring
    /// case and surrounding blanks), and no key makes the lookup panic.
    #[test]
    fn a_key_only_names_a_camera_that_answers_to_it(key in "[ a-zA-Z0-9._-]{0,12}") {
        let table = table();
        let wanted = key.trim().to_lowercase();
        let all = [
            ("rtsp://u:secret@10.0.0.1/hall", ["hall", "camera.hall", "front hall", "hall cam", "uid-hall", "e1"]),
            ("rtsp://10.0.0.2/garden", ["garden", "camera.garden", "uid-garden", "e2", "garden", "garden"]),
            ("rtsp://10.0.0.3/hall2", ["hall", "camera.hall_2", "e3", "hall", "hall", "hall"]),
        ];
        match table.lookup(&key) {
            Resolution::Found(found) => {
                let keys = all.iter().find(|(spec, _)| *spec == found.spec.expose()).unwrap().1;
                prop_assert!(keys.contains(&wanted.as_str()), "{key:?} resolved to {}", found.title);
            }
            Resolution::Ambiguous(_) => prop_assert_eq!(wanted, "hall"),
            Resolution::NotFound { near } => {
                prop_assert!(near.len() <= MAX_NEAR);
                prop_assert!(!all.iter().any(|(_, keys)| keys.contains(&wanted.as_str())));
            }
            other => prop_assert!(false, "{other:?}"),
        }
    }
}
