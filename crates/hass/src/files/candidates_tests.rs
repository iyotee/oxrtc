//! The adapters, one URL form at a time, and the join.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use serde_json::{Value, json};

use super::*;

fn entry(domain: &str, title: &str, data: Value, options: Value) -> ConfigEntry {
    serde_json::from_value(json!({"entry_id": format!("id-{domain}-{title}"), "domain": domain, "title": title, "data": data, "options": options})).unwrap()
}

fn entity(id: &str, entry: &ConfigEntry, extra: Value) -> Entity {
    let mut value = json!({"entity_id": id, "platform": entry.domain, "config_entry_id": entry.entry_id});
    value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    serde_json::from_value(value).unwrap()
}

fn one(e: ConfigEntry) -> Candidate {
    candidates(&[e], &[], &[]).into_iter().next().unwrap()
}

fn spec_of(c: &Candidate) -> String {
    match &c.kind {
        Kind::Static { spec, .. } => spec.expose().to_owned(),
        other => panic!("not static: {other:?}"),
    }
}

fn generic(options: Value) -> Candidate {
    one(entry("generic", "cam", json!({}), options))
}

#[test]
fn generic_stream_source_as_it_stands() {
    let c = generic(json!({"stream_source": "rtsp://10.0.0.5:554/s1"}));
    assert_eq!(spec_of(&c), "rtsp://10.0.0.5:554/s1");
    assert_eq!(c.info, "generic · rtsp · static");
}

#[test]
fn generic_puts_the_entry_login_in_only_when_the_url_has_none_and_both_are_set() {
    let merged = generic(json!({"stream_source": "rtsp://10.0.0.5/s1", "username": "adm in", "password": "p@ss/w"}));
    assert_eq!(spec_of(&merged), "rtsp://adm%20in:p%40ss%2Fw@10.0.0.5/s1");
    let own = generic(json!({"stream_source": "rtsp://u:p@10.0.0.5/s1", "username": "x", "password": "y"}));
    assert_eq!(spec_of(&own), "rtsp://u:p@10.0.0.5/s1");
    let half = generic(json!({"stream_source": "rtsp://10.0.0.5/s1", "username": "x"}));
    assert_eq!(spec_of(&half), "rtsp://10.0.0.5/s1");
    let empty = generic(json!({"stream_source": "rtsp://10.0.0.5/s1", "username": "x", "password": ""}));
    assert_eq!(spec_of(&empty), "rtsp://10.0.0.5/s1");
}

#[test]
fn generic_template_is_a_camera_only_home_assistant_can_serve() {
    for template in ["rtsp://{{ states('sensor.ip') }}/s", "{% if x %}rtsp://a/b{% endif %}", "rtsp://a/{# c #}b"] {
        let c = generic(json!({"stream_source": template}));
        assert!(
            matches!(&c.kind, Kind::NeedsLive(reason) if reason.contains("template Home Assistant renders")),
            "{template}"
        );
        assert!(!format!("{c:?}").contains("states"), "the template text is not repeated");
    }
}

#[test]
fn generic_without_a_stream_is_a_snapshot_asked_at_its_framerate() {
    let c = generic(json!({"still_image_url": "http://10.0.0.5/snap.jpg", "advanced": {"framerate": 2.0}}));
    assert_eq!(
        (spec_of(&c).as_str(), &c.info[..]),
        ("http://10.0.0.5/snap.jpg#interval=500", "generic · snapshot · static")
    );
    assert!(matches!(c.kind, Kind::Static { shape: Shape::Snapshot, .. }));
    assert!(
        spec_of(&generic(json!({"still_image_url": "http://h/s", "advanced": {"framerate": 0.5}})))
            .ends_with("#interval=2000")
    );
    assert!(
        spec_of(&generic(json!({"still_image_url": "http://h/s", "advanced": {"framerate": 1000}})))
            .ends_with("#interval=10")
    );
    assert!(spec_of(&generic(json!({"still_image_url": "http://h/s"}))).ends_with("#interval=500"));
    assert!(
        spec_of(&generic(json!({"still_image_url": "http://h/s", "advanced": {"framerate": 0}})))
            .ends_with("#interval=500")
    );
    let with_login = generic(
        json!({"still_image_url": "https://h/s", "username": "u", "password": "p", "advanced": {"verify_ssl": false}}),
    );
    assert_eq!(spec_of(&with_login), "https://u:p@h/s#interval=500#insecure");
    assert!(matches!(generic(json!({"still_image_url": "{{ x }}"})).kind, Kind::NeedsLive(_)));
    assert!(matches!(generic(json!({"still_image_url": "file:///etc/passwd"})).kind, Kind::Unsupported(_)));
    assert!(matches!(generic(json!({})).kind, Kind::Unsupported(_)));
}

#[test]
fn generic_stream_wins_over_a_still_image() {
    let c = generic(json!({"stream_source": "rtsp://h/s", "still_image_url": "http://h/s.jpg"}));
    assert_eq!(spec_of(&c), "rtsp://h/s");
}

#[test]
fn generic_rtsp_transport_and_tls_options() {
    let tcp = generic(json!({"stream_source": "rtsp://h/s", "advanced": {"rtsp_transport": "tcp"}}));
    assert_eq!(spec_of(&tcp), "rtsp://h/s#transport=tcp");
    assert_eq!(
        spec_of(&generic(json!({"stream_source": "rtsp://h/s", "advanced": {"rtsp_transport": "udp"}}))),
        "rtsp://h/s#transport=udp"
    );
    assert_eq!(
        spec_of(&generic(json!({"stream_source": "rtsps://h/s", "advanced": {"rtsp_transport": "udp_multicast"}}))),
        "rtsps://h/s#transport=multicast"
    );
    assert!(matches!(
        generic(json!({"stream_source": "rtsp://h/s", "advanced": {"rtsp_transport": "http"}})).kind,
        Kind::Unsupported(_)
    ));
    // The transport is an RTSP option: another scheme is left as it is.
    assert_eq!(
        spec_of(&generic(json!({"stream_source": "http://h/v.mjpg", "advanced": {"rtsp_transport": "udp"}}))),
        "http://h/v.mjpg"
    );
    // verify_ssl false: only where the address is TLS.
    assert_eq!(
        spec_of(&generic(json!({"stream_source": "https://h/v.mjpg", "advanced": {"verify_ssl": false}}))),
        "https://h/v.mjpg#insecure"
    );
    assert_eq!(
        spec_of(&generic(json!({"stream_source": "rtsp://h/v", "advanced": {"verify_ssl": false}}))),
        "rtsp://h/v"
    );
    assert_eq!(
        spec_of(&generic(json!({"stream_source": "https://h/v", "advanced": {"verify_ssl": true}}))),
        "https://h/v"
    );
}

#[test]
fn generic_entry_not_migrated_yet_has_its_options_at_the_top() {
    let old =
        generic(json!({"stream_source": "rtsp://h/s", "rtsp_transport": "udp", "verify_ssl": false, "framerate": 4}));
    assert_eq!(spec_of(&old), "rtsp://h/s#transport=udp");
    let both =
        generic(json!({"stream_source": "rtsp://h/s", "rtsp_transport": "udp", "advanced": {"rtsp_transport": "tcp"}}));
    assert_eq!(spec_of(&both), "rtsp://h/s#transport=tcp");
}

#[test]
fn generic_with_a_login_in_the_login_slot_of_an_address_that_is_not_absolute() {
    // yarl only puts a login into an absolute URL: this is left as written.
    assert_eq!(spec_of(&generic(json!({"stream_source": "rtsp:cam", "username": "u", "password": "p"}))), "rtsp:cam");
}

#[test]
fn mjpeg_puts_the_login_in_and_replaces_the_url_s() {
    let c = one(entry(
        "mjpeg",
        "m",
        json!({}),
        json!({"mjpeg_url": "http://h:81/v.mjpg", "username": "u", "password": "p w", "authentication": "digest", "verify_ssl": true}),
    ));
    assert_eq!((spec_of(&c).as_str(), &c.info[..]), ("http://u:p%20w@h:81/v.mjpg", "mjpeg · http · static"));
    let replaced = one(entry(
        "mjpeg",
        "m",
        json!({}),
        json!({"mjpeg_url": "http://old:oldp@h/v", "username": "new", "password": "np"}),
    ));
    assert_eq!(spec_of(&replaced), "http://new:np@h/v");
    let only_user = one(entry("mjpeg", "m", json!({}), json!({"mjpeg_url": "http://old:oldp@h/v", "username": "new"})));
    assert_eq!(spec_of(&only_user), "http://new:oldp@h/v");
    let none = one(entry("mjpeg", "m", json!({}), json!({"mjpeg_url": "http://h/v"})));
    assert_eq!(spec_of(&none), "http://h/v");
    let tls = one(entry("mjpeg", "m", json!({}), json!({"mjpeg_url": "https://h/v", "verify_ssl": false})));
    assert_eq!(spec_of(&tls), "https://h/v#insecure");
    assert!(matches!(one(entry("mjpeg", "m", json!({}), json!({}))).kind, Kind::Unsupported(_)));
}

#[test]
fn mjpeg_entry_made_by_the_yaml_import_keeps_its_keys_in_data() {
    // `mjpeg/config_flow.py` line 205: the import step stores the keys in `data`,
    // the user step in `options` (line 163); a null login is none.
    let data = json!({"mjpeg_url": "http://h/v", "username": null, "password": "", "verify_ssl": true, "authentication": "basic"});
    assert_eq!(spec_of(&one(entry("mjpeg", "m", data, json!({})))), "http://h/v");
}

#[test]
fn foscam_builds_the_rtsp_address_of_the_integration() {
    let data = json!({"host": "10.0.0.9", "port": 88, "username": "adm", "password": "p@ss/w:rd", "stream": "Sub", "rtsp_port": 554});
    let c = one(entry("foscam", "Porch", data, json!({})));
    assert_eq!(
        (spec_of(&c).as_str(), &c.info[..]),
        ("rtsp://adm:p%40ss%2Fw%3Ard@10.0.0.9:554/videoSub", "foscam · rtsp · static")
    );
    let v6 = one(entry(
        "foscam",
        "x",
        json!({"host": "fe80::1", "username": "a", "password": "b", "stream": "Main", "rtsp_port": 554}),
        json!({}),
    ));
    assert_eq!(spec_of(&v6), "rtsp://a:b@[fe80::1]:554/videoMain");
    let none = one(entry("foscam", "x", json!({"host": "h", "stream": "Main", "rtsp_port": 0}), json!({})));
    assert!(matches!(&none.kind, Kind::Unsupported(r) if r.contains("rtsp_port is 0")));
    for bad in [
        json!({"host": "a/b", "rtsp_port": 554}),
        json!({"host": "a@b", "rtsp_port": 554}),
        json!({"rtsp_port": 554}),
        json!({"host": "h"}),
        json!({"host": "h", "rtsp_port": 70000}),
        json!({"host": "h", "rtsp_port": 554, "stream": "a/b"}),
    ] {
        assert!(matches!(one(entry("foscam", "x", bad, json!({}))).kind, Kind::Unsupported(_)));
    }
}

#[test]
fn every_integration_with_a_runtime_address_is_a_live_camera() {
    for domain in [
        "amcrest",
        "android_ip_webcam",
        "axis",
        "doorbird",
        "ezviz",
        "freebox",
        "hikvision",
        "imou",
        "nest",
        "netatmo",
        "onvif",
        "qvr_pro",
        "reolink",
        "shelly",
        "synology_dsm",
        "tplink",
        "tuya",
        "unifiprotect",
        "uvc",
        "vivotek",
    ] {
        let c =
            one(entry(domain, "cam", json!({"host": "10.0.0.1", "username": "u", "password": "SECRET-PW"}), json!({})));
        assert!(matches!(&c.kind, Kind::NeedsLive(r) if r.contains("computed at run time")), "{domain}");
        assert_eq!(c.info, format!("{domain} · live"));
        assert!(!format!("{c:?}").contains("SECRET-PW"));
    }
}

#[test]
fn the_live_table_is_sorted_and_has_no_domain_twice() {
    let domains: Vec<_> = super::adapters::live_domains().collect();
    let mut sorted = domains.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(domains, sorted);
    assert_eq!(domains.len(), 20);
}

#[test]
fn an_entry_that_is_not_a_camera_is_not_listed() {
    let all = [
        entry("backup", "Backup", json!({}), json!({})),
        entry("webrtc", "WebRTC Camera", json!({"url": "http://ha:PW@h/"}), json!({})),
    ];
    assert!(candidates(&all, &[], &[]).is_empty());
}

#[test]
fn an_unknown_integration_that_owns_a_camera_entity_is_live() {
    let e = entry("somecam", "Odd", json!({}), json!({}));
    let ent = entity("camera.odd", &e, json!({}));
    let list = candidates(&[e], &[ent], &[]);
    assert!(
        matches!(&list[0].kind, Kind::NeedsLive(r) if r.contains("integration somecam is not read from Home Assistant's files"))
    );
    assert_eq!(list[0].entities[0].entity_id, "camera.odd");
}

#[test]
fn a_disabled_entry_or_entity_is_listed_but_not_served() {
    let mut e = entry("generic", "off", json!({}), json!({"stream_source": "rtsp://h/s"}));
    e.disabled_by = Some("user".to_owned());
    assert!(matches!(&candidates(&[e], &[], &[])[0].kind, Kind::Unsupported(r) if r.contains("entry is disabled")));
    let e = entry("generic", "on", json!({}), json!({"stream_source": "rtsp://h/s"}));
    let off = entity("camera.on", &e, json!({"disabled_by": "user"}));
    assert!(
        matches!(&candidates(std::slice::from_ref(&e), &[off], &[])[0].kind, Kind::Unsupported(r) if r.contains("camera entity is disabled"))
    );
    // One entity disabled and one alive: the entry is served.
    let off = entity("camera.a", &e, json!({"disabled_by": "user"}));
    let on = entity("camera.b", &e, json!({}));
    assert!(matches!(&candidates(&[e], &[off, on], &[])[0].kind, Kind::Static { .. }));
}

#[test]
fn names_come_from_the_entity_and_its_device() {
    let e = entry("generic", "Title", json!({}), json!({"stream_source": "rtsp://h/s"}));
    let ent = entity(
        "camera.hall",
        &e,
        json!({"name": "Hall", "original_name": "Title", "unique_id": "uid-1", "device_id": "dev1"}),
    );
    let devices: Vec<Device> = serde_json::from_value(
        json!([{"id": "dev1", "name": "Maker", "name_by_user": "Front hall"}, {"id": "dev2", "name": "Other"}]),
    )
    .unwrap();
    let c =
        &candidates(&[e], &[ent, entity("light.x", &entry("g", "t", json!({}), json!({})), json!({}))], &devices)[0];
    assert_eq!(c.device_name.as_deref(), Some("Front hall"));
    assert_eq!(c.entities.len(), 1);
    let first = &c.entities[0];
    assert_eq!(
        (first.name.as_deref(), first.original_name.as_deref(), first.unique_id.as_deref()),
        (Some("Hall"), Some("Title"), Some("uid-1"))
    );
}

#[test]
fn names_are_cleaned_and_cut() {
    let e =
        entry("generic", &format!("a\nb\u{7}{}", "é".repeat(400)), json!({}), json!({"stream_source": "rtsp://h/s"}));
    let title = &candidates(&[e], &[], &[])[0].title;
    assert!(title.starts_with("ab") && title.len() <= MAX_NAME_BYTES && !title.contains('\n'));
}

#[test]
fn the_real_files_give_the_generic_camera() {
    let entries = read_config_entries(include_bytes!("../../tests/fixtures/real/core.config_entries")).unwrap().items;
    let entities = read_entities(include_bytes!("../../tests/fixtures/real/core.entity_registry")).unwrap().items;
    let devices = read_devices(include_bytes!("../../tests/fixtures/real/core.device_registry")).unwrap().items;
    let list = candidates(&entries, &entities, &devices);
    assert_eq!(list.len(), 1, "{list:?}");
    let c = &list[0];
    assert_eq!((c.title.as_str(), c.domain.as_str()), ("127_0_0_1", "generic"));
    assert_eq!(spec_of(c), "rtsp://127.0.0.1:44702/cam1#transport=tcp");
    assert_eq!(c.entities[0].entity_id, "camera.127_0_0_1");
}
