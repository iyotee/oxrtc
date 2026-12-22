use std::collections::HashSet;

use proptest::prelude::*;
use serde_json::{Map, Value, json};

use crate::event::{DATA_MAX_BYTES, EventFactory, ServerInfo, cap_data};
use crate::kind::{EXTERNAL_NAME_MAX, EventKind, KindError, valid_external_name};

const SERVER: ServerInfo<'static> = ServerInfo { name: "oxrtc", version: "0.3.0" };

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[test]
fn kinds_have_unique_names_that_parse_back() {
    let mut names = HashSet::new();
    for kind in EventKind::ALL {
        assert!(names.insert(kind.name()), "{} twice", kind.name());
        if *kind != EventKind::External {
            assert_eq!(EventKind::parse(kind.name()), Ok((*kind, None)));
        }
    }
    assert_eq!(EventKind::ALL.len(), 37);
}

#[test]
fn a_name_outside_the_catalogue_is_refused_and_the_prefix_alone_is_not_a_kind() {
    for bad in ["", "reader", "reader.start", "Reader.started", "reader.started ", "external", "stream.*"] {
        assert_eq!(EventKind::parse(bad), Err(KindError::Unknown), "{bad:?}");
    }
}

#[test]
fn an_external_name_is_lower_case_digits_underscore_and_dash_and_bounded() {
    assert_eq!(EventKind::parse("external.deploy-2_a"), Ok((EventKind::External, Some("deploy-2_a"))));
    for bad in ["external.", "external.Deploy", "external.a b", "external.a.b", "external.a\r\nb"] {
        assert_eq!(EventKind::parse(bad), Err(KindError::BadExternalName), "{bad:?}");
    }
    assert!(valid_external_name(&"a".repeat(EXTERNAL_NAME_MAX)));
    assert!(!valid_external_name(&"a".repeat(EXTERNAL_NAME_MAX + 1)));
}

#[test]
fn the_group_is_the_first_segment() {
    assert_eq!(EventKind::ReaderStarted.group(), "reader");
    assert_eq!(EventKind::RecordSegmentCreated.group(), "record");
    assert_eq!(EventKind::External.group(), "external");
}

#[test]
fn ids_are_32_hex_and_never_repeat_the_boot_id_is_16() {
    let factory = EventFactory::new();
    assert!(is_hex(factory.boot_id(), 16));
    let mut ids = HashSet::new();
    for _ in 0..20_000 {
        let event = factory.make(EventKind::ServerKeepalive, None, Value::Null);
        assert!(is_hex(&event.id, 32), "{}", event.id);
        assert!(ids.insert(event.id));
    }
    assert_ne!(EventFactory::new().boot_id(), factory.boot_id());
}

#[test]
fn the_sequence_starts_at_one_and_no_thread_gets_a_number_twice() {
    let factory = std::sync::Arc::new(EventFactory::new());
    let first = factory.make(EventKind::ServerStarted, None, Value::Null);
    assert_eq!(first.seq, 1);
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let factory = std::sync::Arc::clone(&factory);
            std::thread::spawn(move || {
                (0..2_000).map(|_| factory.make(EventKind::ServerKeepalive, None, Value::Null).seq).collect::<Vec<_>>()
            })
        })
        .collect();
    let mut seen = HashSet::from([1u64]);
    for thread in threads {
        for seq in thread.join().unwrap_or_default() {
            assert!(seen.insert(seq), "{seq} twice");
        }
    }
    assert_eq!(seen.len(), 8_001);
    assert_eq!(seen.iter().max(), Some(&8_001));
}

#[test]
fn the_envelope_has_the_documented_shape() {
    let factory = EventFactory::new();
    let event = factory.make_at(
        1_797_237_000_123,
        EventKind::ReaderStarted,
        None,
        Some("camera1"),
        json!({"reader_type": "rtspSession"}),
    );
    let body = event.envelope(SERVER, factory.boot_id());
    assert_eq!(body["type"], "reader.started");
    assert_eq!(body["time"], "2026-12-14T08:30:00.123Z");
    assert_eq!(body["seq"], 1);
    assert_eq!(body["stream"], "camera1");
    assert_eq!(body["data"]["reader_type"], "rtspSession");
    assert_eq!(body["id"], event.id.as_str());
    assert_eq!(body["server"], json!({"name": "oxrtc", "version": "0.3.0", "boot_id": factory.boot_id()}));
    assert!(body.get("data_truncated").is_none());
    let keys: Vec<_> = body.as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
    assert_eq!(keys.len(), 7, "{keys:?}");
}

#[test]
fn a_streamless_event_has_a_null_stream_and_data_that_is_not_an_object_is_kept() {
    let factory = EventFactory::new();
    let event = factory.make(EventKind::ConfigApplied, None, json!(["a", "b"]));
    assert_eq!(event.envelope(SERVER, "x")["stream"], Value::Null);
    assert_eq!(event.data.get("value"), Some(&json!(["a", "b"])));
    assert!(factory.make(EventKind::ConfigApplied, None, Value::Null).data.is_empty());
}

#[test]
fn an_external_event_carries_its_name_in_the_type_and_a_bad_name_makes_none() {
    let factory = EventFactory::new();
    let event = factory.make_external("deploy", Some("cam"), json!({"v": 1}));
    assert_eq!(event.as_ref().map(|e| e.type_name()), Ok("external.deploy".to_owned()));
    assert_eq!(factory.make_external("Deploy", None, Value::Null).map(|e| e.id), Err(KindError::BadExternalName));
    assert_eq!(factory.make(EventKind::StreamCreated, None, Value::Null).type_name(), "stream.created");
}

#[test]
fn data_over_the_cap_loses_its_biggest_values_first_and_says_so() {
    let factory = EventFactory::new();
    let big = "x".repeat(DATA_MAX_BYTES);
    let event =
        factory.make(EventKind::OnvifEvent, None, json!({"topic": "motion", "blob": big, "also": "y".repeat(100)}));
    assert!(event.data_truncated);
    assert_eq!(event.data.get("blob"), Some(&Value::Null));
    assert_eq!(event.data.get("topic"), Some(&json!("motion")));
    assert_eq!(event.data.get("also"), Some(&json!("y".repeat(100))));
    assert_eq!(event.envelope(SERVER, "b")["data_truncated"], true);
}

#[test]
fn data_exactly_at_the_cap_is_untouched_and_one_byte_more_is_not() {
    // {"k":"<n x>"} is n + 8 bytes.
    let at = DATA_MAX_BYTES - 8;
    let (kept, truncated) = cap_data(Map::from_iter([("k".to_owned(), json!("x".repeat(at)))]), DATA_MAX_BYTES);
    assert!(!truncated);
    assert_eq!(kept.get("k").and_then(Value::as_str).map(str::len), Some(at));
    let (cut, truncated) = cap_data(Map::from_iter([("k".to_owned(), json!("x".repeat(at + 1)))]), DATA_MAX_BYTES);
    assert!(truncated);
    assert_eq!(cut.get("k"), Some(&Value::Null));
}

#[test]
fn thousands_of_small_keys_that_cannot_fit_even_as_null_are_dropped_not_kept() {
    let map: Map<String, Value> = (0..5_000).map(|i| (format!("key_number_{i}"), json!(i))).collect();
    let (kept, truncated) = cap_data(map, DATA_MAX_BYTES);
    assert!(truncated);
    assert!(kept.is_empty());
}

proptest! {
    #[test]
    fn whatever_the_data_the_result_fits_and_a_fitting_input_is_unchanged(
        entries in proptest::collection::vec(("[a-z]{1,12}", "[ -~]{0,3000}"), 0..24),
        max in 64usize..20_000,
    ) {
        let map: Map<String, Value> = entries.into_iter().map(|(k, v)| (k, Value::String(v))).collect();
        let before = serde_json::to_vec(&map).map(|v| v.len()).unwrap_or(usize::MAX);
        let (out, truncated) = cap_data(map.clone(), max);
        let after = serde_json::to_vec(&out).map(|v| v.len()).unwrap_or(usize::MAX);
        prop_assert!(after <= max.max(before.min(max)), "{after} over {max}");
        prop_assert_eq!(truncated, before > max);
        if !truncated {
            prop_assert_eq!(out, map);
        }
    }

    #[test]
    fn any_text_parses_or_is_refused_never_panics(text in ".{0,100}") {
        let _ = EventKind::parse(&text);
        let _ = valid_external_name(&text);
    }
}
