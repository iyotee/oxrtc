//! The stable twins of the fuzz targets: the same harnesses, under proptest.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use proptest::prelude::*;

use super::*;

fn cases() -> u32 {
    std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(512)
}

/// Values a client sends: SDP-like text, candidate lines, line ends, `a=`.
fn value() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=-\r\na=candidate:1 1 udp 1 1.2.3.4 9 typ host\r\n".to_owned()),
        Just("candidate:1 1 udp 2130706431 192.168.1.2 5000 typ host".to_owned()),
        Just("a=candidate:1 1 udp 1 1.2.3.4 9 typ host\r\na=ice-ufrag:x".to_owned()),
        // `mse` codec lists: go2rtc's player's, and pieces of them.
        Just("avc1.640029,avc1.64002A,avc1.640033,hvc1.1.6.L153.B0,mp4a.40.2,mp4a.40.5,flac,opus".to_owned()),
        "((avc1|avc3|hvc1|hev1|HEV1|mp4a|opus|flac|vp09)(\\.[0-9A-Za-z]{0,6}){0,3}[, ]{0,2}){0,6}",
        "[ -~\\r\\n\\t]{0,80}",
    ]
}

fn kind() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("webrtc/offer".to_owned()),
        Just("webrtc".to_owned()),
        Just("webrtc/candidate".to_owned()),
        Just("mse".to_owned()),
        Just("hls".to_owned()),
        Just("mjpeg".to_owned()),
        Just("mp4".to_owned()),
        "[a-z/]{0,12}",
    ]
}

/// A message as a client could write it: the value a string, an offer
/// object, a number or absent; a string with a field no handler reads,
/// holding a `\u` escape written by hand, a lone surrogate half the time
/// (the fuzz target's crash of 2026-11-21, which `json!` never writes); or
/// the type and the value as an array (its third crash).
fn message() -> impl Strategy<Value = String> {
    let escape = prop_oneof![0xd800u16..0xe000, any::<u16>()];
    (kind(), value(), 0u8..6, escape).prop_map(|(kind, value, shape, escape)| {
        let value = match shape {
            0 => serde_json::json!(value),
            1 => serde_json::json!({ "type": "offer", "sdp": value, "ice_servers": [] }),
            2 => serde_json::json!(7),
            3 => return serde_json::json!({ "type": kind }).to_string(),
            4 => return serde_json::json!([kind, value]).to_string(),
            _ => {
                let (kind, value) = (serde_json::json!(kind), serde_json::json!(value));
                return format!(r#"{{"type":{kind},"value":{value},"extra":"\u{escape:04x}"}}"#);
            }
        };
        serde_json::json!({ "type": kind, "value": value }).to_string()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Any bytes.
    #[test]
    fn ws_random_bytes(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(ws_message(&data), Ok(()));
    }

    /// Plausible messages, and the same with bytes flipped.
    #[test]
    fn ws_plausible_messages(text in message(), flip in prop::option::of((any::<prop::sample::Index>(), any::<u8>()))) {
        let mut data = text.into_bytes();
        if let Some((at, byte)) = flip
            && !data.is_empty()
        {
            let at = at.index(data.len());
            data[at] = byte;
        }
        prop_assert_eq!(ws_message(&data), Ok(()));
    }
}

/// The committed seeds of the fuzz target pass.
#[test]
fn ws_message_seeds_pass() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/ws_message");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let data = std::fs::read(entry.unwrap().path()).unwrap();
        assert_eq!(ws_message(&data), Ok(()));
        replayed += 1;
    }
    assert!(replayed >= 4, "only {replayed} seeds under {}", seeds.display());
}

/// Queries of `stream.mp4` as clients write them: the keys go2rtc reads,
/// codec names right and wrong, durations, and names to save under with
/// quotes, line ends, slashes and characters that are not ASCII.
fn mp4_query_text() -> impl Strategy<Value = String> {
    let key = prop_oneof![
        Just("src"),
        Just("mp4"),
        Just("video"),
        Just("audio"),
        Just("duration"),
        Just("filename"),
        Just("queue"),
        Just("rotate"),
    ];
    let value = prop_oneof![
        Just(String::new()),
        Just("flac".to_owned()),
        Just("all".to_owned()),
        "(h264|h265|hevc|aac|opus|pcma|pcmu|l16|jpeg|copy|any|vp9|mp3)(,(h264|aac|opus|pcma)){0,2}",
        "[0-9]{1,11}",
        // A plus sign before the number, as a client writes it encoded
        // (a bare `+` is a space in a query): Go's Atoi takes it.
        "%2B[0-9]{0,11}",
        "-?[0-9]{0,3}\\.[0-9]{0,2}",
        "[ -~]{0,40}",
        "(%22|%0D%0A|%2F|%5C|%00|%CF%80|%C3%A9|%FF|[a-z. ]){0,30}",
        "\\PC{0,200}",
    ];
    prop::collection::vec((key, value), 0..8).prop_map(|pairs| {
        pairs
            .iter()
            .map(|(k, v)| if v.is_empty() { (*k).to_owned() } else { format!("{k}={v}") })
            .collect::<Vec<_>>()
            .join("&")
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Any bytes.
    #[test]
    fn mp4_query_random_bytes(data in prop::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(mp4_query(&data), Ok(()));
    }

    /// Plausible queries.
    #[test]
    fn mp4_query_plausible(query in mp4_query_text()) {
        prop_assert_eq!(mp4_query(query.as_bytes()), Ok(()));
    }
}

/// The committed seeds of the fuzz target pass.
#[test]
fn mp4_query_seeds_pass() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/mp4_query");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let data = std::fs::read(entry.unwrap().path()).unwrap();
        assert_eq!(mp4_query(&data), Ok(()));
        replayed += 1;
    }
    assert!(replayed >= 4, "only {replayed} seeds under {}", seeds.display());
}

/// A configuration file as an operator writes one: sections in any order,
/// `streams:` in block style with entries of one source or a list, comments
/// and blank lines anywhere, LF or CRLF.
fn config_file() -> impl Strategy<Value = String> {
    let source = prop_oneof![
        Just("rtsp://user:pw@192.168.1.10/x".to_owned()),
        Just("ffmpeg:cam#video=h264".to_owned()),
        Just("\"rtsp://a/b#timeout=5\"".to_owned()),
        "rtsp://[a-z]{1,6}/[a-z]{0,4}",
    ];
    let name = prop_oneof![Just("cam".to_owned()), Just("camera.f7".to_owned()), "[a-z_]{1,8}"];
    let entry = (name, prop::collection::vec(source, 1..3), any::<bool>(), any::<bool>()).prop_map(
        |(name, sources, list, comment)| {
            let mut out = if comment { "  # about it\n".to_owned() } else { String::new() };
            if list || sources.len() > 1 {
                out.push_str(&format!("  {name}:\n"));
                for source in sources {
                    out.push_str(&format!("    - {source}\n"));
                }
            } else {
                out.push_str(&format!("  {name}: {}\n", sources[0]));
            }
            out
        },
    );
    let streams = prop::collection::vec(entry, 0..5).prop_map(|entries| format!("streams:\n{}", entries.concat()));
    let other = prop_oneof![
        Just("api:\n  token: t\n".to_owned()),
        Just("log:\n  level: info\n".to_owned()),
        Just("# a comment\n\n".to_owned()),
        Just("rtsp:\n  listen: \"127.0.0.1:8554\"\n".to_owned()),
    ];
    (
        prop::collection::vec(other, 0..3),
        streams,
        prop::collection::vec(
            prop_oneof![Just("ffmpeg:\n  bin: ffmpeg\n".to_owned()), Just("\n# end\n".to_owned())],
            0..2,
        ),
        any::<bool>(),
    )
        .prop_map(|(before, streams, after, crlf)| {
            let text = format!("{}{streams}{}", before.concat(), after.concat());
            if crlf { text.replace('\n', "\r\n") } else { text }
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_text_keeps_the_config_invariants(text in "[ -~\r\n\t]{0,200}") {
        prop_assert_eq!(config_text(text.as_bytes()), Ok(()));
    }

    #[test]
    fn an_operators_file_is_edited_in_place(text in config_file()) {
        prop_assert_eq!(config_text(text.as_bytes()), Ok(()));
        // A block-style file that parses (the generator may write a name
        // twice, which YAML refuses) is always edited in place, and its
        // comments outside the entry stay.
        let parses = serde_norway::from_str::<serde_norway::Value>(&text).is_ok();
        for (name, set) in [("camera.f7", Some(vec!["rtsp://b/y".to_owned()])), ("cam", None)] {
            let out = crate::config_patch::patch_stream(&text, name, set.as_deref());
            if !parses {
                continue;
            }
            prop_assert!(out.is_some(), "{:?}", text);
            let out = out.unwrap_or_default();
            prop_assert!(out.matches("# end").count() == text.matches("# end").count(), "{:?}", out);
            prop_assert!(out.matches("# a comment").count() == text.matches("# a comment").count(), "{:?}", out);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Any bytes: a `Host`, a NUL, an `If-None-Match`.
    #[test]
    fn web_headers_random_bytes(data in prop::collection::vec(any::<u8>(), 0..200)) {
        prop_assert_eq!(web_headers(&data), Ok(()));
    }

    /// Hosts and tag lists as clients write them, and as an attacker would.
    #[test]
    fn web_headers_as_written(
        host in prop_oneof![
            Just("127.0.0.1:1984".to_owned()),
            Just("[::1]:1984".to_owned()),
            "[a-z0-9.:\\[\\]-]{0,40}",
            "[ -~]{0,40}",
        ],
        tags in prop::collection::vec(prop_oneof![
            Just(crate::web::tag_of(b"oxrtc")),
            Just(format!("W/{}", crate::web::tag_of(b"oxrtc"))),
            Just(format!("W/W/{}", crate::web::tag_of(b"oxrtc"))),
            Just("*".to_owned()),
            Just("W/*".to_owned()),
            "[ -~]{0,20}",
        ], 0..4),
    ) {
        let data = format!("{host}\0{}", tags.join(", "));
        prop_assert_eq!(web_headers(data.as_bytes()), Ok(()));
    }
}

/// The committed seeds of the fuzz target pass.
#[test]
fn web_headers_seeds_pass() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/web_headers");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let data = std::fs::read(entry.unwrap().path()).unwrap();
        assert_eq!(web_headers(&data), Ok(()));
        replayed += 1;
    }
    assert!(replayed >= 3, "only {replayed} seeds under {}", seeds.display());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Any bytes: a `Cookie` header, a line end, a login's body.
    #[test]
    fn login_request_random_bytes(data in prop::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(login_request(&data), Ok(()));
    }

    /// Cookie headers and login bodies as browsers and attackers write them.
    #[test]
    fn login_request_as_written(
        pairs in prop::collection::vec(prop_oneof![
            "oxrtc_session=[A-Za-z0-9_-]{0,50}",
            "__Host-oxrtc_session=\"?[ -~]{0,20}",
            "[a-z_]{1,10}=[ -:<-~]{0,20}",
            "[ -~]{0,20}",
        ], 0..8),
        body in prop_oneof![
            "\\{\"token\": \"[ -!#-~]{0,30}\"\\}",
            "\\{\"username\": \"[a-z]{0,8}\", \"password\": \"[ -!#-~]{0,30}\"\\}",
            "\\{\"token\": \"[a-z]{0,8}\", \"username\": \"a\"\\}",
            "[ -~]{0,60}",
        ],
    ) {
        let data = format!("{}\n{body}", pairs.join("; "));
        prop_assert_eq!(login_request(data.as_bytes()), Ok(()));
    }
}

/// The committed seeds of the `login_request` fuzz target pass.
#[test]
fn login_request_seeds_pass() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/login_request");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let data = std::fs::read(entry.unwrap().path()).unwrap();
        assert_eq!(login_request(&data), Ok(()));
        replayed += 1;
    }
    assert!(replayed >= 3, "only {replayed} seeds under {}", seeds.display());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// Any bytes: a path, a line end, a body.
    #[test]
    fn rtsptoweb_forms_random_bytes(data in prop::collection::vec(any::<u8>(), 0..400)) {
        prop_assert_eq!(rtsptoweb_request(&data), Ok(()));
    }

    /// Requests as the library and an attacker write them.
    #[test]
    fn rtsptoweb_forms_as_written(
        id in prop_oneof![Just("camera:front".to_owned()), "[a-zA-Z0-9_.:-]{0,70}", "[ -~]{0,30}"],
        channel in prop_oneof![Just("0".to_owned()), "[0-9]{0,12}", "[ -~]{0,6}"],
        url in prop_oneof![
            Just("rtsp://admin:pw@cam.invalid/live".to_owned()),
            "[ -~]{0,80}",
            "[a-z]{1,10}://[ -~]{0,5000}",
        ],
        key in prop_oneof![Just("0".to_owned()), Just("1".to_owned()), "[ -~]{0,4}"],
        offer in "[ -~\\r\\n]{0,200}",
    ) {
        let definition = serde_json::json!({"name": id, "channels": {key.clone(): {"name": "ch", "url": url}}});
        let data = format!("/stream/{id}/channel/{channel}/add\n{definition}");
        prop_assert_eq!(rtsptoweb_request(data.as_bytes()), Ok(()));
        let form = format!(
            "/stream/{id}/channel/{channel}/webrtc\ndata={}",
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, offer.as_bytes())
        );
        prop_assert_eq!(rtsptoweb_request(form.as_bytes()), Ok(()));
    }

    /// The older server's form and the batch bodies, as written and as attacked.
    #[test]
    fn rtsptoweb_forms_older_server(
        url in prop_oneof![
            Just("rtsp://admin:pw@cam.invalid/live".to_owned()),
            "[ -~]{0,80}",
            "[a-z]{1,10}://[ -~]{0,2500}",
        ],
        offer in "[ -~\\r\\n]{0,200}",
        ids in prop::collection::vec("[ -~]{0,20}", 0..6),
        many in 0usize..300,
    ) {
        let form = format!(
            "/stream\nurl={}&sdp64={}",
            url.replace('%', "%25").replace('&', "%26"),
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, offer.as_bytes())
        );
        prop_assert_eq!(rtsptoweb_request(form.as_bytes()), Ok(()));
        let streams: serde_json::Map<String, serde_json::Value> = (0..many)
            .map(|n| (format!("s{n}"), serde_json::json!({"channels": {"0": {"url": url}}})))
            .collect();
        let add = format!("/streams/multi/control/add\n{}", serde_json::json!({"streams": streams}));
        prop_assert_eq!(rtsptoweb_request(add.as_bytes()), Ok(()));
        let delete = format!("/streams/multi/control/delete\n{}", serde_json::json!(ids));
        prop_assert_eq!(rtsptoweb_request(delete.as_bytes()), Ok(()));
    }
}

/// The committed seeds of the fuzz target pass.
#[test]
fn rtsptoweb_forms_seeds_pass() {
    let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/rtsptoweb_forms");
    let mut replayed = 0;
    for entry in std::fs::read_dir(&seeds).unwrap() {
        let data = std::fs::read(entry.unwrap().path()).unwrap();
        assert_eq!(rtsptoweb_request(&data), Ok(()));
        replayed += 1;
    }
    assert!(replayed >= 4, "only {replayed} seeds under {}", seeds.display());
}

/// A `paths:` section: names, keys of the table with values of every kind
/// (some wrong), a secret or two, a pattern.
fn paths_section() -> impl Strategy<Value = String> {
    let key = prop_oneof![
        Just("source"),
        Just("sourceOnDemand"),
        Just("record"),
        Just("recordPath"),
        Just("srtReadPassphrase"),
        Just("whepBearerToken"),
        Just("sourceOnDemandCloseAfter"),
        Just("recordMaxPartSize"),
        Just("publishPass"),
        Just("runOnDemand"),
        Just("rtspTransport"),
        Just("maxReaders"),
        Just("sourceRedirect"),
        Just("nosuch"),
    ];
    let value = prop_oneof![
        Just("rtsp://user:pw@h:554/x"),
        Just("srt://h:1?streamid=s3cret"),
        Just("yes"),
        Just("no"),
        Just("maybe"),
        Just("10s"),
        Just("1d"),
        Just("50M"),
        Just("redirect"),
        Just("publisher"),
        Just("tcp"),
        Just("3"),
        Just("./rec/%path/%Y-%m-%d"),
        Just("0123456789abc"),
        Just("<redacted>"),
        Just("x y z"),
    ];
    let name = prop_oneof![
        Just("cam"),
        Just("a/b"),
        Just("all_others"),
        Just("'~^cam(\\d+)$'"),
        Just("all"),
        Just("bad name")
    ];
    let settings = prop::collection::vec((key, value), 0..5);
    prop::collection::vec((name, settings), 0..4).prop_map(|entries| {
        let mut text = String::from("pathDefaults:\n  sourceOnDemand: no\npaths:\n");
        for (name, settings) in entries {
            text.push_str(&format!("  {name}:\n"));
            for (key, value) in settings {
                text.push_str(&format!("    {key}: {value}\n"));
            }
        }
        text
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn any_text_keeps_the_paths_invariants(text in "[ -~\r\n\t]{0,200}") {
        prop_assert_eq!(paths_config(text.as_bytes()), Ok(()));
    }

    #[test]
    fn a_path_section_keeps_the_paths_invariants(text in paths_section()) {
        prop_assert_eq!(paths_config(text.as_bytes()), Ok(()));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// The query of `POST /api/ffmpeg` and the `src` of `POST /api/streams?dst=`, in the
    /// shapes a client sends, and in any bytes.
    #[test]
    fn a_talk_request_is_refused_or_read_within_its_bounds(
        key in prop_oneof![Just("file"), Just("live"), Just("url"), Just("text"), Just("voice"), Just("volume"), Just("loop"), Just("duration"), Just("dst")],
        value in prop_oneof![
            "[ -~]{0,40}",
            "(%[0-9A-Fa-f]{2}|[a-z./:#=?&-]){0,60}",
            Just("-1".to_owned()), Just("nan".to_owned()), Just("1e999".to_owned()), Just("86401".to_owned()),
        ],
        raw in proptest::collection::vec(any::<u8>(), 0..300),
    ) {
        prop_assert_eq!(talk_query(format!("{key}={value}").as_bytes()), Ok(()));
        prop_assert_eq!(talk_query(format!("dst=cam&{key}={value}&file=a").as_bytes()), Ok(()));
        prop_assert_eq!(talk_query(format!("ffmpeg:{value}#audio=pcma#input=file").as_bytes()), Ok(()));
        prop_assert_eq!(talk_query(&raw), Ok(()));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    /// The `dst` of an ingest in the shapes a client sends and in any bytes, and the head of a
    /// body that is anything.
    #[test]
    fn an_ingest_names_a_stream_a_recorder_could_write_and_its_head_is_told_stably(
        dst in prop_oneof!["[ -~]{0,40}", "(%[0-9A-Fa-f]{2}|[a-z./:#=?&_-]){0,60}", Just("..".to_owned()), Just("_publish".to_owned())],
        head in proptest::collection::vec(any::<u8>(), 0..600),
        raw in proptest::collection::vec(any::<u8>(), 0..300),
    ) {
        let mut data = format!("dst={dst}\0").into_bytes();
        data.extend_from_slice(&head);
        prop_assert_eq!(ingest_query(&data), Ok(()));
        prop_assert_eq!(ingest_query(&raw), Ok(()));
    }
}

#[test]
fn a_long_value_is_refused_not_played() {
    let long = "a".repeat(70_000);
    assert_eq!(talk_query(format!("file={long}").as_bytes()), Ok(()));
    assert_eq!(talk_query(format!("ffmpeg:{long}").as_bytes()), Ok(()));
}
