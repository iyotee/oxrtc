//! The fuzz targets' harnesses on stable, under proptest: random bytes, files
//! close enough to Home Assistant's to reach the adapters, and the real files
//! cut and flipped.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use proptest::prelude::*;
use serde_json::{Value, json};

use crate::fuzzing::{SEPARATOR, entries_bytes, storage_bytes};

/// Cases per property: 1000 in `cargo test`, more for a soak run with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

const ENTRIES: &[u8] = include_bytes!("../tests/fixtures/real/core.config_entries");
const ENTITIES: &[u8] = include_bytes!("../tests/fixtures/real/core.entity_registry");
const DEVICES: &[u8] = include_bytes!("../tests/fixtures/real/core.device_registry");

/// Any JSON value, a few levels deep.
fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(|n| json!(n)),
        any::<f64>().prop_map(|n| json!(n)),
        "[ -~]{0,24}".prop_map(Value::String),
        prop::sample::select(vec![
            "rtsp://u:pw1234567@h/s",
            "http://h/v.mjpg",
            "{{ x }}",
            "https://h/s.jpg",
            "udp",
            "tcp",
            "udp_multicast",
            "http",
            "Main",
            "fe80::1"
        ])
        .prop_map(|s| json!(s)),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::hash_map("[a-z_]{1,16}", inner, 0..5).prop_map(|m| json!(m)),
        ]
    })
}

/// The keys the adapters look for, with any value.
fn field_map() -> impl Strategy<Value = Value> {
    let keys = [
        "stream_source",
        "still_image_url",
        "mjpeg_url",
        "username",
        "password",
        "host",
        "port",
        "rtsp_port",
        "stream",
        "rtsp_transport",
        "verify_ssl",
        "framerate",
        "authentication",
        "advanced",
    ];
    prop::collection::vec((prop::sample::select(keys.to_vec()), any_json()), 0..8)
        .prop_map(|pairs| Value::Object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()))
}

fn files() -> impl Strategy<Value = Vec<u8>> {
    let entry = (prop::sample::select(vec!["generic", "mjpeg", "foscam", "reolink", "onvif", "somecam", "webrtc"]), field_map(), field_map(), any_json(), prop::option::of("[a-z]{3,8}")).prop_map(
        |(domain, data, options, title, disabled)| json!({"entry_id": format!("{domain}-{}", title), "domain": domain, "title": title, "data": data, "options": options, "disabled_by": disabled}),
    );
    let entity = ("[a-z]{1,6}", any_json(), prop::option::of("[a-z]{1,6}")).prop_map(|(name, extra, disabled)| json!({"entity_id": format!("camera.{name}"), "config_entry_id": "generic-null", "name": extra, "disabled_by": disabled, "device_id": "d"}));
    (prop::collection::vec(entry, 0..6), prop::collection::vec(entity, 0..6)).prop_map(|(entries, entities)| {
        let a = json!({"version": 1, "key": "core.config_entries", "data": {"entries": entries}});
        let b = json!({"version": 1, "key": "core.entity_registry", "data": {"entities": entities}});
        let c = json!({"version": 1, "key": "core.device_registry", "data": {"devices": [{"id": "d", "name": "n", "name_by_user": 3}]}});
        [a.to_string().into_bytes(), vec![SEPARATOR], b.to_string().into_bytes(), vec![SEPARATOR], c.to_string().into_bytes()].concat()
    })
}

#[test]
fn the_harness_reads_the_real_files() {
    let all = [ENTRIES, &[SEPARATOR], ENTITIES, &[SEPARATOR], DEVICES].concat();
    assert_eq!(storage_bytes(&all), Ok(()));
}

#[test]
fn a_short_input_is_not_a_crash() {
    for data in [&b""[..], b"\x1e", b"\x1e\x1e", b"{", b"\x00"] {
        assert_eq!(storage_bytes(data), Ok(()));
        assert_eq!(entries_bytes(data), Ok(()));
    }
}

#[test]
fn fuzz_seeds_replay() {
    for (target, harness) in [
        ("hass_storage", storage_bytes as fn(&[u8]) -> Result<(), String>),
        ("hass_entries", entries_bytes),
        ("hass_yaml", crate::fuzzing::yaml_bytes),
    ] {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds").join(target);
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let path = entry.unwrap().path();
            let data = std::fs::read(&path).unwrap();
            assert_eq!(harness(&data), Ok(()), "{}", path.display());
            replayed += 1;
        }
        assert!(replayed >= 5, "only {replayed} seeds under {}", seeds.display());
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn random_bytes(data in prop::collection::vec(any::<u8>(), 0..3000)) {
        prop_assert_eq!(storage_bytes(&data), Ok(()));
        prop_assert_eq!(entries_bytes(&data), Ok(()));
    }

    #[test]
    fn plausible_files(data in files()) {
        prop_assert_eq!(storage_bytes(&data), Ok(()));
    }

    #[test]
    fn plausible_entries(pick in any::<u8>(), data in field_map(), options in field_map(), title in any_json()) {
        let mut bytes = vec![pick];
        for part in [&data, &options, &title] {
            bytes.extend_from_slice(part.to_string().as_bytes());
            bytes.push(SEPARATOR);
        }
        prop_assert_eq!(entries_bytes(&bytes), Ok(()));
    }

    #[test]
    fn the_real_files_cut_and_flipped(cut in 0usize..6000, flips in prop::collection::vec((0usize..6000, any::<u8>()), 0..8)) {
        let mut all = [ENTRIES, &[SEPARATOR], ENTITIES, &[SEPARATOR], DEVICES].concat();
        all.truncate(cut.max(1));
        for (at, byte) in flips {
            if let Some(slot) = all.get_mut(at) {
                *slot = byte;
            }
        }
        prop_assert_eq!(storage_bytes(&all), Ok(()));
    }
}

mod ws_message_twin {
    use proptest::prelude::*;

    use super::cases;
    use crate::fuzzing::ws_message;

    /// What Home Assistant says, close enough to reach every arm of the reader.
    fn near_a_frame() -> impl Strategy<Value = Vec<u8>> {
        let kinds = prop::sample::select(vec![
            "auth_required",
            "auth_ok",
            "auth_invalid",
            "result",
            "event",
            "pong",
            "ping",
            "bogus",
        ]);
        let message = (kinds, any::<u64>(), any::<bool>(), "[ -~\u{1}\u{1b}]{0,300}").prop_map(|(kind, id, success, text)| {
            let text = text.replace(['"', '\\'], "");
            format!(
                r#"{{"id":{id},"type":"{kind}","success":{success},"message":"{text}","ha_version":"{text}","error":{{"code":"{text}","message":"{text}"}},"result":{{"a":[1,2]}},"event":{{}}}}"#
            )
        });
        prop_oneof![
            message.clone().prop_map(String::into_bytes),
            prop::collection::vec(message, 0..5).prop_map(|m| format!("[{}]", m.join(",")).into_bytes()),
        ]
    }

    /// The events of an offer's subscription and the client configuration, with fields of every shape.
    fn near_a_webrtc_frame() -> impl Strategy<Value = Vec<u8>> {
        let kind = prop::sample::select(vec!["session", "answer", "candidate", "error", "other"]);
        let field = prop_oneof![
            "[ -~\u{1}\u{7f}\n]{0,600}".prop_map(|t: String| format!("\"{}\"", t.replace(['"', '\\'], ""))),
            Just("7".to_owned()),
            Just("null".to_owned()),
            Just("[]".to_owned()),
            Just("{}".to_owned()),
        ];
        let urls = prop::collection::vec(
            prop_oneof![
                "(stun|stuns|turn|turns|http|file):[a-z0-9.:]{0,40}".prop_map(|u| format!("\"{u}\"")),
                field.clone()
            ],
            0..12,
        );
        let server = (urls, field.clone(), field.clone()).prop_map(|(u, user, cred)| {
            format!(r#"{{"urls":[{}],"username":{user},"credential":{cred}}}"#, u.join(","))
        });
        let config = (prop::collection::vec(server, 0..14), field.clone()).prop_map(|(servers, channel)| {
            format!(
                r#"{{"id":1,"type":"result","success":true,"result":{{"configuration":{{"iceServers":[{}]}},"dataChannel":{channel}}}}}"#,
                servers.join(",")
            )
        });
        let event = (kind, field.clone(), field.clone(), field).prop_map(|(kind, a, b, c)| {
            format!(
                r#"{{"id":1,"type":"event","event":{{"type":"{kind}","session_id":{a},"answer":{b},"candidate":{{"candidate":{c},"sdpMid":{a}}},"code":{b},"message":{c}}}}}"#
            )
        });
        prop_oneof![config, event].prop_map(String::into_bytes)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn webrtc_events_and_configurations_of_any_shape_hold_the_invariants(data in near_a_webrtc_frame()) {
            prop_assert_eq!(ws_message(&data), Ok(()));
        }

        #[test]
        fn any_bytes_are_read_or_refused(data in prop::collection::vec(any::<u8>(), 0..2048)) {
            prop_assert_eq!(ws_message(&data), Ok(()));
        }

        #[test]
        fn frames_near_the_real_ones_hold_the_invariants(data in near_a_frame()) {
            prop_assert_eq!(ws_message(&data), Ok(()));
        }

        #[test]
        fn a_real_frame_cut_anywhere_is_never_a_panic(cut in 0usize..200) {
            let frame = br#"{"id":4,"type":"result","success":false,"error":{"code":"home_assistant_error","message":"Camera not found"}}"#;
            prop_assert_eq!(ws_message(&frame[..cut.min(frame.len())]), Ok(()));
        }
    }

    #[test]
    fn the_webrtc_events_and_configurations_of_the_real_exchange_hold_the_invariants() {
        let real = br#"{"id":1,"type":"event","event":{"type":"candidate","candidate":{"candidate":"candidate:1 1 udp 2130706429 127.0.0.1 38845 typ host","sdpMLineIndex":0}}}"#;
        assert_eq!(ws_message(real), Ok(()));
        let config = br#"{"id":1,"type":"result","success":true,"result":{"configuration":{"iceServers":[{"urls":["stun:a:3478","http://x"]},{"urls":"turn:t","username":"u","credential":"c"}]},"dataChannel":"d"}}"#;
        assert_eq!(ws_message(config), Ok(()));
        // An oversized answer is a protocol refusal, not memory: the reader says so and the harness holds.
        let big =
            format!(r#"{{"id":1,"type":"event","event":{{"type":"answer","answer":"{}"}}}}"#, "a".repeat(100_000));
        assert_eq!(ws_message(big.as_bytes()), Ok(()));
        let many = format!(
            r#"{{"id":1,"type":"result","success":true,"result":{{"configuration":{{"iceServers":[{}]}}}}}}"#,
            vec![r#"{"urls":["stun:s"]}"#; 5000].join(",")
        );
        assert_eq!(ws_message(many.as_bytes()), Ok(()));
    }

    #[test]
    fn deep_and_wide_input_is_refused_without_a_stack_overflow() {
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert_eq!(ws_message(deep.as_bytes()), Ok(()));
        let wide = format!("[{}]", vec!["{}"; 100_000].join(","));
        assert_eq!(ws_message(wide.as_bytes()), Ok(()));
    }
}

mod yaml_twin {
    use proptest::prelude::*;

    use super::cases;
    use crate::fuzzing::{SEPARATOR, YAML_FILES, yaml_bytes};

    /// Pieces of a Home Assistant configuration, put together at random: they
    /// reach the tags, the includes, the aliases and the adapters.
    const PIECES: &[&str] = &[
        "camera:\n",
        "camera ffmpeg:\n",
        "homeassistant:\n  packages: !include_dir_named packages\n",
        "  - platform: ffmpeg\n    name: Door\n    input: -i rtsp://h/door\n",
        "  - platform: generic\n    name: Yard\n    still_image_url: http://h/s.jpg\n    username: u\n    password: hunter2hunter2\n",
        "  - platform: mjpeg\n    mjpeg_url: http://h/v.mjpg\n",
        "  - platform: uvc\n    nvr: 10.0.0.2\n    key: abc\n",
        "camera: !include cameras.yaml\n",
        "camera: !include_dir_merge_list cams\n",
        "camera: !include_dir_list cams\n",
        "camera: !include_dir_named cams\n",
        "  - !include cams/a.yaml\n",
        "  - !include ../up.yaml\n",
        "  - !include /absolute.yaml\n",
        "    input: !secret k\n",
        "    password: !secret k\n",
        "k: rtsp://u:hunter2hunter2@h/x\n",
        "x: &a [1, 2, 3]\n",
        "  - platform: generic\n    stream_source: *a\n",
        "  - <<: *a\n    name: M\n",
        "    input: !env_var HOME\n",
        "    input: !unknown thing\n",
        "# a comment\n",
        "\t\n",
        "- platform: ffmpeg\n  input: rtsp://h/p\n",
    ];

    fn file() -> impl Strategy<Value = Vec<u8>> {
        prop::collection::vec(prop::sample::select(PIECES), 0..8).prop_map(|parts| parts.concat().into_bytes())
    }

    fn files() -> impl Strategy<Value = Vec<u8>> {
        prop::collection::vec(file(), YAML_FILES.len()).prop_map(|files| files.join(&SEPARATOR))
    }

    #[test]
    fn short_inputs_are_not_a_crash() {
        for data in
            [&b""[..], b"\x1e", b"\x1e\x1e\x1e\x1e\x1e\x1e\x1e", b"{", b"\x00", b"!include", b"camera: !include"]
        {
            assert_eq!(yaml_bytes(data), Ok(()), "{data:?}");
        }
    }

    #[test]
    fn a_dotdot_inside_a_longer_name_is_a_name_not_a_way_out() {
        // A plain scalar over two lines is one text: `cameras.yaml - !include ../up.yaml`.
        let data = b"camera: !include cameras.yaml\n  - !include ../up.yaml\n";
        assert_eq!(yaml_bytes(data), Ok(()));
    }

    #[test]
    fn the_seeds_cut_and_flipped_hold_the_invariants() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/hass_yaml");
        for entry in std::fs::read_dir(seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            for cut in (0..data.len()).step_by(7) {
                assert_eq!(yaml_bytes(&data[..cut]), Ok(()), "cut at {cut}");
            }
            for at in (0..data.len()).step_by(5) {
                let mut flipped = data.clone();
                flipped[at] ^= 0x55;
                assert_eq!(yaml_bytes(&flipped), Ok(()), "flip at {at}");
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn yaml_random_bytes(data in prop::collection::vec(any::<u8>(), 0..3000)) {
            prop_assert_eq!(yaml_bytes(&data), Ok(()));
        }

        #[test]
        fn yaml_plausible_files(data in files()) {
            prop_assert_eq!(yaml_bytes(&data), Ok(()));
        }
    }
}
