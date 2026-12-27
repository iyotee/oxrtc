use super::*;
use crate::config::{Layer, load_layers_tree, parse};

fn layers(pieces: &[&str]) -> Vec<Layer> {
    pieces.iter().map(|p| Layer::of_argument(p).unwrap_or(Layer::Inline((*p).to_owned()))).collect()
}

fn effective(pieces: &[&str]) -> Effective {
    load_layers_tree(&layers(pieces)).expect("loads").effective()
}

fn text(pieces: &[&str]) -> String {
    effective(pieces).to_yaml()
}

#[test]
fn every_leaf_names_its_source_and_a_default_says_so() {
    let shown = text(&[
        "{api: {allow_unauthenticated: true, listen: '127.0.0.1:0'}}",
        "{log: {level: debug}}",
        "api.max_streams=7",
    ]);
    assert!(shown.contains("listen: 127.0.0.1:0  # source 1: inline"), "{shown}");
    assert!(shown.contains("level: debug  # source 2: inline"), "{shown}");
    assert!(shown.contains("max_streams: 7  # source 3: api.max_streams"), "{shown}");
    assert!(shown.contains("# default"), "{shown}");
}

#[test]
fn a_secret_is_never_written_whatever_the_path_it_came_by() {
    let shown = text(&[
        "{api: {password: hunter2, username: opuser-xyz}, rtsp: {username: u, password: hunter3}, env: {CAM_PASS: hunter4}}",
        "{streams: {a: ['rtsp://admin:hunter5@10.0.0.1/x', 'ffmpeg:rtsp://u:hunter6@h/y#video=copy']}}",
        "webrtc.ice_servers=[{urls: 'turn:t.example:3478', username: hunter7, credential: hunter8}]",
        "api.token=hunter9",
    ]);
    for secret in ["hunter2", "hunter3", "hunter4", "hunter5", "hunter6", "hunter7", "hunter8", "hunter9"] {
        assert!(!shown.contains(secret), "{secret} in:\n{shown}");
    }
    assert!(shown.contains("password: '***'") || shown.contains("password: ***"), "{shown}");
    assert!(shown.contains("opuser-xyz"), "the user name is not a secret: {shown}");
    assert!(shown.contains("rtsp://***@10.0.0.1/x"), "{shown}");
}

#[test]
fn a_registered_secret_is_hidden_wherever_it_turns_up() {
    let _ = oxrtc_core::secret_values::register("zebra-quartz-77");
    let shown = text(&["{api: {allow_unauthenticated: true}, ffmpeg: {t: 'x -key zebra-quartz-77 y'}}"]);
    assert!(!shown.contains("zebra-quartz-77"), "{shown}");
}

#[test]
fn the_text_is_yaml_that_reads_back_as_the_same_tree() {
    let loaded = load_layers_tree(&layers(&[
        "{api: {allow_unauthenticated: true}, streams: {a: ['rtsp://h/x', 'ffmpeg:y#video=copy'], 'b.c': ['rtsp://h/z']}}",
        "{webrtc: {candidates: ['1.2.3.4:8555', 'x']}, log: {level: warn, api: debug}}",
    ]))
    .expect("loads");
    let effective = loaded.effective();
    let again: Value = serde_norway::from_str(&effective.to_yaml()).expect("the output is YAML");
    assert_eq!(&again, effective.tree());
}

#[test]
fn the_defaults_filled_in_change_nothing_a_start_would_do() {
    for pieces in [
        &["{}"][..],
        &["{api: {allow_unauthenticated: true}}"],
        &["{api: {allow_unauthenticated: true}, streams: {a: ['rtsp://h/x']}, hls: {segment_ms: 500}}"],
    ] {
        let original = load_layers_tree(&layers(pieces)).expect("loads");
        let shown = original.effective().to_yaml();
        let (_, said) = parse(&shown).unwrap_or_else(|e| panic!("{e}:\n{shown}"));
        assert!(said.is_empty(), "{said:?}\n{shown}");
        // Fed back as a source it loads: every default is written down. (That
        // it is the same effective configuration is `tests/config_print.rs`'s,
        // a process of its own: a secret another test registered here hides
        // a port number that happens to equal it.)
        load_layers_tree(&[Layer::Inline(shown.clone())]).expect("reads back");
    }
}

#[test]
fn a_mask_fed_back_is_refused_where_a_credential_belongs() {
    for (piece, key) in [
        ("{api: {password: '***'}}", "api.password"),
        ("{api: {token: '***'}}", "api.token"),
        ("{webrtc: {ice_servers: [{urls: 'turn:t', credential: '***'}]}}", "webrtc.ice_servers[].credential"),
        ("{streams: {a: ['rtsp://***@h/x']}}", "streams.a[]"),
    ] {
        let error = load_layers_tree(&layers(&[piece])).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains(key) && error.contains("mask"), "{piece}: {error}");
    }
    // The three characters elsewhere are only text.
    assert!(load_layers_tree(&layers(&["{api: {token: t}, ffmpeg: {x: '***'}}"])).is_ok());
}

#[test]
fn json_carries_the_tree_the_provenance_and_the_sources() {
    let json = effective(&["{api: {allow_unauthenticated: true}}", "log.level=trace"]).to_json();
    assert_eq!(json["config"]["log"]["level"], "trace");
    assert_eq!(json["provenance"]["log.level"], "source 2: log.level");
    assert_eq!(json["provenance"]["api.allow_unauthenticated"], "source 1: inline");
    assert_eq!(json["sources"][0], "inline");
}

#[test]
fn control_characters_never_reach_the_text() {
    let mut effective = Effective::new(
        &serde_norway::from_str::<Value>("{a: \"x\\ny\", \"b\\nc\": 1}").unwrap_or(Value::Null),
        &Provenance::default(),
        vec!["a\nb".into()],
    );
    effective.from_env("a", "OXRTC_A\r\nX");
    let shown = effective.to_yaml();
    assert!(shown.lines().all(|line| !line.is_empty()), "{shown:?}");
    let back: Value = serde_norway::from_str(&shown).expect("YAML");
    assert_eq!(&back, effective.tree());
}

#[test]
fn an_empty_tree_is_an_empty_map() {
    let shown = Effective::new(&Value::Null, &Provenance::default(), Vec::new());
    assert!(shown.to_yaml().lines().count() > 1, "defaults fill an empty document");
}

#[test]
fn a_path_secret_and_a_credential_header_are_hidden_like_a_registry_secret() {
    let shown =
        text(&["{api: {allow_unauthenticated: true}, paths: {cam1: {readPass: rp-leak-1, publishPass: pp-leak-2, \
         srtReadPassphrase: srt-leak-3, whepBearerToken: whep-leak-4, readUser: ru-leak-5}}, \
         pathDefaults: {srtPublishPassphrase: srtpub-leak-6}, \
         hooks: {endpoints: {h1: {url: 'http://host.example/hook', headers: {Authorization: 'Bearer hdr-leak-7', \
         X-Api-Key: hdr-leak-8, Cookie: hdr-leak-9, X-Note: visible-note}}}}}"]);
    for leak in [
        "rp-leak-1",
        "pp-leak-2",
        "srt-leak-3",
        "whep-leak-4",
        "ru-leak-5",
        "srtpub-leak-6",
        "hdr-leak-7",
        "hdr-leak-8",
        "hdr-leak-9",
    ] {
        assert!(!shown.contains(leak), "{leak} in:\n{shown}");
    }
    assert!(shown.contains("visible-note"), "a header that carries no credential stays readable: {shown}");
}

#[test]
fn a_mask_fed_back_into_a_path_secret_or_a_credential_header_is_refused() {
    for (piece, key) in [
        ("{paths: {cam1: {readPass: '***'}}}", "paths.cam1.readPass"),
        ("{pathDefaults: {srtReadPassphrase: '***'}}", "pathDefaults.srtReadPassphrase"),
        (
            "{hooks: {endpoints: {h1: {url: 'http://host.example/hook', headers: {Authorization: '***'}}}}}",
            "hooks.endpoints.h1.headers.Authorization",
        ),
    ] {
        let error = load_layers_tree(&layers(&[piece])).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains(key) && error.contains("mask"), "{piece}: {error}");
    }
}
