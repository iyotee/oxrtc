use serde_json::Value;

use super::*;

#[test]
fn the_text_is_the_same_every_time_and_small() {
    let first = schema_text();
    assert_eq!(first, schema_text());
    assert!(first.len() < MAX_SCHEMA_BYTES, "{} bytes", first.len());
    assert!(first.ends_with("}\n"));
}

fn property<'a>(schema: &'a Value, path: &str) -> &'a Value {
    let mut at = schema;
    for segment in path.split('.') {
        at = at["properties"].get(segment).unwrap_or_else(|| panic!("{path}: no {segment}"));
    }
    at
}

#[test]
fn a_key_has_its_type_its_default_its_range_and_its_summary() {
    let schema = schema();
    let streams = property(&schema, "api.max_streams");
    assert_eq!(streams["type"], "integer");
    assert_eq!(streams["minimum"], 1);
    assert_eq!(streams["default"], 512);
    assert!(streams["description"].as_str().is_some_and(|d| d.starts_with("streams at once")));
    let frame = property(&schema, "api.max_frame_mib");
    assert_eq!((frame["minimum"].as_u64(), frame["maximum"].as_u64()), (Some(1), Some(4096)));
    assert_eq!(property(&schema, "api.local_auth")["default"], true);
    assert_eq!(property(&schema, "hass.mode")["enum"][0], "auto");
    assert_eq!(property(&schema, "rtsp.transports")["default"][0], "tcp");
    assert_eq!(property(&schema, "rtsp.client.udp_ports")["default"][1], 60999);
}

#[test]
fn every_section_and_the_top_refuse_a_key_they_do_not_know() {
    let schema = schema();
    assert_eq!(schema["additionalProperties"], false);
    for name in ["api", "rtsp", "webrtc", "hls", "talk", "hass", "sources", "app"] {
        assert_eq!(property(&schema, name)["additionalProperties"], false, "{name}");
    }
}

#[test]
fn the_maps_take_any_name_with_their_value_schema() {
    let schema = schema();
    let streams = property(&schema, "streams");
    assert_eq!(streams["additionalProperties"]["anyOf"][1]["maxItems"], 8);
    assert_eq!(property(&schema, "log")["additionalProperties"]["enum"][0], "trace");
    assert_eq!(property(&schema, "paths")["additionalProperties"]["anyOf"][0]["$ref"], "#/definitions/path");
    assert_eq!(property(&schema, "pathDefaults")["allOf"][0]["$ref"], "#/definitions/path");
    let path = &schema["definitions"]["path"]["properties"];
    assert!(path["source"].is_object() && path["maxReaders"].is_object());
    assert_eq!(path["sourceOnDemand"]["default"], false);
    assert_eq!(path["fallback"]["deprecated"], true);
    assert!(property(&schema, "vendors")["additionalProperties"]["properties"]["base_url"].is_object());
    assert_eq!(property(&schema, "webrtc.ice_servers")["items"]["required"][0], "urls");
}

#[test]
fn what_go2rtc_has_and_oxrtc_does_not_serve_is_deprecated_with_its_hint() {
    let schema = schema();
    for path in ["api.static_dir", "rtsp.default_query", "rmtp", "rtmp", "exec", "homekit"] {
        let mut at = &schema;
        let mut found = true;
        for segment in path.split('.') {
            match at["properties"].get(segment) {
                Some(next) => at = next,
                None => found = false,
            }
        }
        if path == "rmtp" {
            assert!(!found, "a typo is not a go2rtc key");
            continue;
        }
        assert!(found, "{path}");
        assert_eq!(at["deprecated"], true, "{path}");
        assert!(at["description"].as_str().is_some_and(|d| d.starts_with("Not served: ")), "{path}");
    }
    assert!(property(&schema, "xiaomi")["description"].as_str().is_some());
}
