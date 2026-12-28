#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use serde_json::{Value, json};

use super::*;
use crate::files::Shape;
use crate::resolve::Table;
use crate::seam::Resolution;

fn raw(platform: &str, config: Value) -> RawCamera {
    RawCamera { platform: platform.to_owned(), config: config.as_object().cloned().unwrap_or_default() }
}

fn registered(entity_id: &str, platform: &str, unique_id: &str, extra: Value) -> Entity {
    let mut value = json!({"entity_id": entity_id, "platform": platform, "unique_id": unique_id});
    value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    serde_json::from_value(value).unwrap()
}

fn ffmpeg(name: &str, input: &str) -> RawCamera {
    raw("ffmpeg", json!({"name": name, "input": input}))
}

fn one(camera: RawCamera) -> Candidate {
    yaml_candidates(&[camera], &[]).into_iter().next().unwrap()
}

fn spec_of(candidate: &Candidate) -> String {
    match &candidate.kind {
        Kind::Static { spec, .. } => spec.expose().to_owned(),
        other => panic!("not static: {other:?}"),
    }
}

#[test]
fn an_ffmpeg_camera_is_its_last_word_and_has_the_entity_id_of_its_name() {
    let c = one(ffmpeg("Front Door", "-rtsp_transport tcp -i rtsp://user:pw@10.0.0.5:554/door"));
    assert_eq!(spec_of(&c), "rtsp://user:pw@10.0.0.5:554/door");
    assert_eq!(c.title, "Front Door");
    assert_eq!(c.domain, "ffmpeg");
    assert_eq!(c.info, "ffmpeg · rtsp · static");
    let entity = &c.entities[0];
    assert_eq!(entity.entity_id, "camera.front_door");
    assert_eq!(entity.name.as_deref(), Some("Front Door"));
    assert!(!entity.disabled);
}

#[test]
fn a_plain_address_is_the_input() {
    assert_eq!(spec_of(&one(ffmpeg("A", "rtsp://h/x"))), "rtsp://h/x");
}

#[test]
fn extra_arguments_do_not_change_the_address() {
    let c = one(raw("ffmpeg", json!({"name": "A", "input": "rtsp://h/x", "extra_arguments": "-vf scale=640:-1"})));
    assert_eq!(spec_of(&c), "rtsp://h/x");
}

#[test]
fn the_last_word_must_be_an_address() {
    for input in ["/dev/video0", "-f v4l2 -i /dev/video0", "rtsp://h/x -vf scale=1", "", "-i", "://x"] {
        let c = one(ffmpeg("A", input));
        assert!(matches!(c.kind, Kind::Unsupported(_)), "{input:?} gave {:?}", c.kind);
    }
    let none = one(raw("ffmpeg", json!({"name": "A"})));
    assert!(matches!(none.kind, Kind::Unsupported(_)));
    let numbers = one(raw("ffmpeg", json!({"name": "A", "input": 5})));
    assert!(matches!(numbers.kind, Kind::Unsupported(_)));
}

#[test]
fn the_reason_of_a_refused_input_never_holds_the_input() {
    let c = one(ffmpeg("A", "-i rtsp://user:hunter2@h/x\u{1}y"));
    let Kind::Unsupported(reason) = &c.kind else { panic!("{:?}", c.kind) };
    assert!(!reason.contains("hunter2"), "{reason}");
}

#[test]
fn a_trailing_newline_of_a_block_scalar_is_not_part_of_the_address() {
    assert_eq!(spec_of(&one(ffmpeg("A", "-i rtsp://h/x\n"))), "rtsp://h/x");
}

#[test]
fn a_camera_with_no_name_has_the_name_of_its_platform() {
    let cameras = [raw("ffmpeg", json!({"input": "rtsp://h/a"})), raw("ffmpeg", json!({"input": "rtsp://h/b"}))];
    let found = yaml_candidates(&cameras, &[]);
    assert_eq!(found[0].title, "FFmpeg");
    assert_eq!(found[0].entities[0].entity_id, "camera.ffmpeg");
    assert_eq!(found[1].entities[0].entity_id, "camera.ffmpeg_2");
}

#[test]
fn two_cameras_of_one_name_get_a_suffix_as_home_assistant_does() {
    let cameras = [ffmpeg("Door", "rtsp://h/a"), ffmpeg("door", "rtsp://h/b"), ffmpeg("DOOR", "rtsp://h/c")];
    let ids: Vec<String> = yaml_candidates(&cameras, &[]).iter().map(|c| c.entities[0].entity_id.clone()).collect();
    assert_eq!(ids, ["camera.door", "camera.door_2", "camera.door_3"]);
}

#[test]
fn a_number_as_a_name_is_its_text() {
    let c = one(raw("ffmpeg", json!({"name": 2, "input": "rtsp://h/x"})));
    assert_eq!(c.title, "2");
    assert_eq!(c.entities[0].entity_id, "camera.2");
}

#[test]
fn a_name_this_build_cannot_slugify_has_no_entity_id_but_is_still_found_by_its_name() {
    let c = one(ffmpeg("Камера", "rtsp://h/x"));
    assert!(c.entities.is_empty());
    assert_eq!(c.title, "Камера");
    let table = Table::build(vec![c]);
    assert!(matches!(table.lookup("Камера"), Resolution::Found(..)), "found by its name");
}

#[test]
fn a_platform_with_no_adapter_is_left_out() {
    let found = yaml_candidates(
        &[raw("light", json!({"name": "x"})), raw("local_file", json!({"name": "y"})), ffmpeg("A", "rtsp://h/x")],
        &[],
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "A");
}

#[test]
fn a_camera_platform_that_needs_the_live_api_is_listed_as_such() {
    let c = one(raw("uvc", json!({"name": "Garage", "nvr": "10.0.0.2", "key": "abc"})));
    assert!(matches!(c.kind, Kind::NeedsLive(_)), "{:?}", c.kind);
    assert_eq!(c.info, "uvc · live");
    assert_eq!(c.entities[0].entity_id, "camera.garage");
    let unnamed = yaml_candidates(&[raw("uvc", json!({"nvr": "x"}))], &[]);
    assert!(unnamed.is_empty(), "no name and no default: no way to name it");
}

#[test]
fn the_generic_and_mjpeg_platforms_of_an_older_installation_go_through_the_same_adapters() {
    let generic = one(raw(
        "generic",
        json!({"name": "Yard", "stream_source": "rtsp://h/yard", "username": "u", "password": "p", "verify_ssl": false}),
    ));
    assert_eq!(spec_of(&generic), "rtsp://u:p@h/yard");
    let still = one(raw("generic", json!({"name": "Still", "still_image_url": "http://h/snap.jpg"})));
    assert!(matches!(still.kind, Kind::Static { shape: Shape::Snapshot, .. }));
    assert!(still.info.contains("snapshot"));
    let unnamed = one(raw("generic", json!({"stream_source": "rtsp://h/x"})));
    assert_eq!(unnamed.title, "Generic Camera");
    let mjpeg = one(raw("mjpeg", json!({"name": "M", "mjpeg_url": "http://h/video.mjpg"})));
    assert!(matches!(mjpeg.kind, Kind::Static { .. }), "{:?}", mjpeg.kind);
    assert_eq!(mjpeg.title, "M");
    assert_eq!(one(raw("mjpeg", json!({"mjpeg_url": "http://h/v"}))).title, "Mjpeg Camera");
}

#[test]
fn a_template_in_a_yaml_generic_camera_needs_the_live_api() {
    let c = one(raw("generic", json!({"name": "T", "stream_source": "rtsp://{{ states('sensor.ip') }}/x"})));
    assert!(matches!(c.kind, Kind::NeedsLive(_)), "{:?}", c.kind);
}

#[test]
fn the_registry_entity_of_the_same_unique_id_wins_for_the_id_and_the_names() {
    let entities = [
        registered("camera.porch_cam", "ffmpeg", "door-1", json!({"name": "Porch", "original_name": "Door"})),
        registered("camera.other", "ffmpeg", "another", json!({})),
    ];
    let cameras = [raw("ffmpeg", json!({"name": "Door", "input": "rtsp://h/x", "unique_id": "door-1"}))];
    let c = yaml_candidates(&cameras, &entities).remove(0);
    let entity = &c.entities[0];
    assert_eq!(entity.entity_id, "camera.porch_cam");
    assert_eq!(entity.name.as_deref(), Some("Porch"));
    assert_eq!(entity.original_name.as_deref(), Some("Door"));
    assert_eq!(entity.unique_id.as_deref(), Some("door-1"));
    let table = Table::build(vec![c]);
    for key in ["Door", "camera.porch_cam", "Porch", "door-1"] {
        assert!(matches!(table.lookup(key), Resolution::Found(..)), "{key}");
    }
}

#[test]
fn a_disabled_registry_entity_makes_the_camera_unusable() {
    let entities = [registered("camera.door", "ffmpeg", "d", json!({"disabled_by": "user"}))];
    let cameras = [raw("ffmpeg", json!({"name": "Door", "input": "rtsp://h/x", "unique_id": "d"}))];
    let c = yaml_candidates(&cameras, &entities).remove(0);
    assert!(matches!(c.kind, Kind::Unsupported(_)));
    assert!(c.entities[0].disabled);
}

#[test]
fn a_registry_entity_of_another_platform_or_of_a_config_entry_is_not_this_camera() {
    let entities = [
        registered("camera.wrong_platform", "generic", "d", json!({})),
        registered("camera.from_entry", "ffmpeg", "d", json!({"config_entry_id": "abc"})),
    ];
    let cameras = [raw("ffmpeg", json!({"name": "Door", "input": "rtsp://h/x", "unique_id": "d"}))];
    let c = yaml_candidates(&cameras, &entities).remove(0);
    assert_eq!(c.entities[0].entity_id, "camera.door");
}

#[test]
fn a_unique_id_nobody_registered_keeps_the_name_made_id() {
    let cameras = [raw("ffmpeg", json!({"name": "Door", "input": "rtsp://h/x", "unique_id": "nobody"}))];
    let c = yaml_candidates(&cameras, &[]).remove(0);
    assert_eq!(c.entities[0].entity_id, "camera.door");
    assert_eq!(c.entities[0].unique_id.as_deref(), Some("nobody"));
}

#[test]
fn the_cameras_come_out_in_file_order_and_each_is_found_by_its_entity_id_and_its_name() {
    let cameras = [ffmpeg("Door", "rtsp://h/a"), ffmpeg("Yard", "rtsp://h/b")];
    let table = Table::build(yaml_candidates(&cameras, &[]));
    assert_eq!(table.len(), 2);
    let Resolution::Found(found) = table.lookup("camera.yard") else { panic!("not found") };
    assert_eq!(found.spec.expose(), "rtsp://h/b");
    assert!(matches!(table.lookup("door"), Resolution::Found(..)));
}

#[test]
fn a_candidate_never_prints_its_password() {
    let c = one(ffmpeg("A", "-i rtsp://user:hunter2@h/x"));
    assert!(!format!("{c:?}").contains("hunter2"), "{c:?}");
}

#[test]
fn control_characters_in_a_name_are_dropped() {
    let c = one(ffmpeg("Door\u{1b}[31m\n", "rtsp://h/x"));
    assert!(!c.title.contains('\u{1b}') && !c.title.contains('\n'), "{:?}", c.title);
}

#[test]
fn many_cameras_of_one_name_are_read_in_bounded_time() {
    let cameras: Vec<RawCamera> = (0..2000).map(|n| ffmpeg("Same Name", &format!("rtsp://h/{n}"))).collect();
    let started = std::time::Instant::now();
    let found = yaml_candidates(&cameras, &[]);
    assert_eq!(found.len(), 2000);
    assert_eq!(found[1999].entities[0].entity_id, "camera.same_name_2000");
    assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
}

#[test]
fn a_name_whose_id_the_registry_already_holds_gets_the_next_free_one() {
    let entities = [registered("camera.door", "generic", "x", json!({"config_entry_id": "e"}))];
    let c = yaml_candidates(&[ffmpeg("Door", "rtsp://h/x")], &entities).remove(0);
    assert_eq!(c.entities[0].entity_id, "camera.door_2");
}
