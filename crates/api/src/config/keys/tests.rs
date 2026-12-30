use std::collections::BTreeSet;

use super::*;

#[test]
fn every_path_is_one_row() {
    let mut seen = BTreeSet::new();
    for key in all() {
        assert!(seen.insert(key.path), "{} is two rows", key.path);
        assert!(key.path.starts_with(key.section()), "{}", key.path);
        assert!(!key.summary.is_empty() && !key.summary.ends_with('.'), "{}: {:?}", key.path, key.summary);
    }
    assert!(seen.len() > 120, "{}", seen.len());
}

#[test]
fn each_section_file_holds_only_its_own_rows() {
    let names = [
        "api",
        "rtsp",
        "webrtc",
        "rtmp",
        "streams",
        "publish",
        "preload",
        "ffmpeg",
        "hls",
        "record",
        "playback",
        "talk",
        "onvif",
        "always_available",
        "hass",
        "hooks",
        "sources",
        "vendors",
        "log",
        "app",
        "profiling",
        "metrics",
        "paths",
        "env",
    ];
    for (rows, name) in SECTIONS.iter().zip(names) {
        assert!(!rows.is_empty(), "{name}");
        for key in rows.iter() {
            assert_eq!(key.section(), name, "{}", key.path);
        }
    }
}

#[test]
fn a_range_is_a_range_and_a_default_sits_inside_it() {
    for key in all() {
        if let Kind::Int { min, max, .. } = key.kind {
            assert!(max.is_none_or(|max| max >= min), "{}", key.path);
            if let Some(default) = key.default.and_then(|d| d.parse::<u64>().ok()) {
                assert!(default >= min && max.is_none_or(|max| default <= max), "{}: {default}", key.path);
            }
        }
    }
}

#[test]
fn a_document_nests_the_path_and_the_companions() {
    let key = find("webrtc.ice_servers[].username").expect("a row");
    let tree = key.document(Value::String("u".to_owned()));
    let text = serde_norway::to_string(&tree).expect("a document");
    assert!(text.contains("ice_servers:") && text.contains("username: u") && text.contains("urls"), "{text}");
}

#[test]
fn the_secret_rows_are_the_credentials() {
    let secrets: Vec<&str> = all().filter(|k| k.secret).map(|k| k.path).collect();
    for expected in ["api.password", "api.token", "rtsp.password", "streams.<name>", "webrtc.ice_servers[].credential"]
    {
        assert!(secrets.contains(&expected), "{expected} is not marked secret: {secrets:?}");
    }
}

#[test]
fn a_secret_row_has_no_default() {
    for key in all().filter(|k| k.secret) {
        assert!(key.default.is_none(), "{} is a secret with a default: the schema would publish it", key.path);
    }
}
