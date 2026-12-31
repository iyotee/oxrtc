use super::*;
use crate::config::{Layer, keys, load_layers_tree_with};

fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
}

fn applied(pairs: &[(&str, &str)]) -> Applied {
    apply(&env(pairs)).unwrap_or_else(|e| panic!("{e}"))
}

fn plain(error: ConfigError) -> String {
    error.to_string().trim_start_matches("invalid configuration: ").to_owned()
}

fn error(pairs: &[(&str, &str)]) -> String {
    apply(&env(pairs)).map(|_| String::new()).unwrap_or_else(plain)
}

/// The one piece of a single variable, as the tree it makes.
fn tree_of(name: &str, value: &str) -> Value {
    let mut pieces = applied(&[(name, value)]).pieces;
    assert_eq!(pieces.len(), 1, "{name}");
    pieces.remove(0).tree
}

fn at<'a>(tree: &'a Value, path: &str) -> &'a Value {
    path.split('.').fold(tree, |node, key| node.get(key).unwrap_or(&Value::Null))
}

#[test]
fn a_scalar_is_read_by_its_kind() {
    assert_eq!(at(&tree_of("OXRTC_API_LISTEN", "127.0.0.1:0"), "api.listen"), &Value::from("127.0.0.1:0"));
    assert_eq!(at(&tree_of("OXRTC_APP_STRICT", "yes"), "app.strict"), &Value::Bool(true));
    let t = tree_of("OXRTC_API_MAX_CONNECTIONS_PER_IP", "7");
    assert_eq!(at(&t, "api.max_connections_per_ip"), &Value::Number(7.into()));
    assert_eq!(at(&tree_of("OXRTC_RTSP_CLIENT_TRANSPORT", "TCP"), "rtsp.client.transport"), &Value::from("tcp"));
}

#[test]
fn the_name_is_matched_without_regard_to_case() {
    let t = tree_of("oxrtc_api_listen", ":1984");
    assert_eq!(at(&t, "api.listen"), &Value::from(":1984"));
}

#[test]
fn a_list_is_comma_separated_and_empty_means_empty() {
    let t = tree_of("OXRTC_WEBRTC_CANDIDATES", "192.168.1.20,203.0.113.5:8555");
    assert_eq!(at(&t, "webrtc.candidates"), &Value::Sequence(vec!["192.168.1.20".into(), "203.0.113.5:8555".into()]));
    assert_eq!(at(&tree_of("OXRTC_WEBRTC_CANDIDATES", ""), "webrtc.candidates"), &Value::Sequence(vec![]));
}

#[test]
fn a_list_of_maps_is_built_by_index() {
    let got = applied(&[
        ("OXRTC_WEBRTC_ICE_SERVERS_0_URLS", "turn:t.example.net:3478"),
        ("OXRTC_WEBRTC_ICE_SERVERS_0_USERNAME", "u"),
        ("OXRTC_WEBRTC_ICE_SERVERS_0_CREDENTIAL", "long-enough-secret"),
        ("OXRTC_WEBRTC_ICE_SERVERS_1_URLS", "stun:s.example.net:3478,stun:s2.example.net"),
    ]);
    assert_eq!(got.pieces.len(), 1);
    let servers = at(&got.pieces[0].tree, "webrtc.ice_servers");
    let first = servers.get(0).unwrap_or(&Value::Null);
    assert_eq!(at(first, "username"), &Value::from("u"));
    assert_eq!(at(first, "urls"), &Value::Sequence(vec!["turn:t.example.net:3478".into()]));
    let second = servers.get(1).unwrap_or(&Value::Null);
    assert_eq!(at(second, "urls").as_sequence().map(Vec::len), Some(2));
    assert!(got.secrets.contains(&"long-enough-secret".to_owned()), "a credential is a secret");
    assert!(!got.secrets.contains(&"turn:t.example.net:3478".to_owned()));
}

#[test]
fn a_stream_is_named_by_the_lowercased_name_and_its_sources_by_index() {
    let t = tree_of("OXRTC_STREAMS_GARDEN", "rtsp://user:pw@10.0.0.2/x");
    assert_eq!(at(&t, "streams.garden"), &Value::from("rtsp://user:pw@10.0.0.2/x"));
    let got = applied(&[
        ("OXRTC_STREAMS_PORCH_1", "ffmpeg:porch#video=h264,audio=aac"),
        ("OXRTC_STREAMS_PORCH_0", "rtsp://10.0.0.3/x"),
    ]);
    let sources = at(&got.pieces[0].tree, "streams.porch");
    assert_eq!(sources, &Value::Sequence(vec!["rtsp://10.0.0.3/x".into(), "ffmpeg:porch#video=h264,audio=aac".into()]));
    assert!(got.secrets.is_empty(), "a source's own credentials are masked by their shape");
    let t = tree_of("OXRTC_STREAMS_CAM_12", "rtsp://h/x");
    assert_eq!(at(&t, "streams.cam_12"), &Value::from("rtsp://h/x"), "two digits are part of the name");
}

#[test]
fn the_other_maps_are_by_name_too() {
    assert_eq!(at(&tree_of("OXRTC_LOG_RTSP", "DEBUG"), "log.rtsp"), &Value::from("debug"));
    assert_eq!(at(&tree_of("OXRTC_FFMPEG_MJPEG", "-c:v mjpeg"), "ffmpeg.mjpeg"), &Value::from("-c:v mjpeg"));
    assert_eq!(
        at(&tree_of("OXRTC_ENV_MY_TOKEN", "x"), "env.MY_TOKEN"),
        &Value::from("x"),
        "an env name keeps its case"
    );
    assert_eq!(
        at(&tree_of("OXRTC_VENDORS_ACME_BASE_URL", "https://a.example"), "vendors.acme.base_url"),
        &Value::from("https://a.example")
    );
}

#[test]
fn a_fixed_key_beats_a_map_of_the_same_section() {
    assert_eq!(at(&tree_of("OXRTC_LOG_LEVEL", "warn"), "log.level"), &Value::from("warn"));
    assert_eq!(at(&tree_of("OXRTC_FFMPEG_BIN", "/usr/bin/ffmpeg"), "ffmpeg.bin"), &Value::from("/usr/bin/ffmpeg"));
    assert_eq!(at(&tree_of("OXRTC_FFMPEG_MAX_PROCESSES", "3"), "ffmpeg.max_processes"), &Value::Number(3.into()));
}

#[test]
fn the_keys_of_a_path_are_read_as_mediamtx_reads_them() {
    let t = tree_of("OXRTC_PATHS_CAM2_SOURCE", "rtsp://10.0.0.9/x");
    assert_eq!(at(&t, "paths.cam2.source"), &Value::from("rtsp://10.0.0.9/x"));
    let t = tree_of("OXRTC_PATHS_CAM2_SOURCEONDEMAND", "yes");
    assert_eq!(at(&t, "paths.cam2.sourceOnDemand"), &Value::Bool(true));
    let t = tree_of("OXRTC_PATHDEFAULTS_SOURCE_ON_DEMAND", "no");
    assert_eq!(at(&t, "pathDefaults.sourceOnDemand"), &Value::Bool(false));
}

#[test]
fn an_error_names_the_variable_and_never_the_value() {
    let said = error(&[("OXRTC_WEBRTC_MAX_SESSIONS", "lots-of-secret-text")]);
    assert_eq!(said, "OXRTC_WEBRTC_MAX_SESSIONS: expected a whole number of at least 1");
    let said = error(&[("OXRTC_APP_STRICT", "hunter2")]);
    assert!(said.starts_with("OXRTC_APP_STRICT: "), "{said}");
    assert!(!said.contains("hunter2"));
    let big = "x".repeat(MAX_VALUE_BYTES + 1);
    let said = error(&[("OXRTC_API_PASSWORD", &big)]);
    assert!(said.starts_with("OXRTC_API_PASSWORD: ") && said.len() < 200, "{said}");
    assert!(error(&[("OXRTC_WEBRTC_ICE_SERVERS_99_URLS", "stun:x")]).starts_with("OXRTC_WEBRTC_ICE_SERVERS_99_URLS: "));
}

#[test]
fn two_variables_for_one_key_are_an_error_naming_both() {
    let said = error(&[("OXRTC_API_LISTEN", ":1"), ("oxrtc_api_listen", ":2")]);
    assert_eq!(said, "OXRTC_API_LISTEN and oxrtc_api_listen both set api.listen");
    let said = error(&[("OXRTC_STREAMS_CAM", "rtsp://h/a"), ("OXRTC_STREAMS_CAM_0", "rtsp://h/b")]);
    assert_eq!(said, "OXRTC_STREAMS_CAM and OXRTC_STREAMS_CAM_0 both set streams.cam");
    let said = error(&[("OXRTC_STREAMS_CAM_0", "rtsp://h/a"), ("OXRTC_STREAMS_CAM", "rtsp://h/b")]);
    assert_eq!(said, "OXRTC_STREAMS_CAM and OXRTC_STREAMS_CAM_0 both set streams.cam");
}

#[test]
fn a_variable_that_matches_nothing_is_a_warning_naming_it() {
    let got = applied(&[("OXRTC_API_LISTAN", ":1984")]);
    assert!(got.pieces.is_empty());
    assert_eq!(got.warnings.len(), 1);
    assert!(got.warnings[0].starts_with("unknown key OXRTC_API_LISTAN"), "{:?}", got.warnings);
    assert!(!got.warnings[0].contains(":1984"));
    assert!(crate::config::is_strict_warning(&got.warnings[0]), "app.strict turns it into an error");
}

#[test]
fn the_variables_that_are_not_configuration_are_left_alone() {
    let reserved = [
        "OXRTC_CONFIG",
        "OXRTC_FFMPEG",
        "OXRTC_GO2RTC",
        "OXRTC_BENCH_LIP_SYNC",
        "OXRTC_DAEMON_CHILD",
        // Set for a whole job of the CI, so every binary its tests start sees them.
        "OXRTC_PLAYWRIGHT_FROM",
        "OXRTC_BROWSER_CHANNEL",
    ];
    for name in reserved {
        let got = applied(&[(name, "x")]);
        assert!(got.pieces.is_empty() && got.warnings.is_empty(), "{name}");
    }
}

#[test]
fn no_reserved_name_is_also_a_key() {
    let table = patterns();
    for name in RESERVED {
        let rest = name.strip_prefix(PREFIX).unwrap_or(name);
        assert!(matches!(resolve(&table, rest), Ok(None)), "{name} would set a key");
    }
}

/// The variable that sets a registry row, written as its page says.
fn variable_of(path: &str) -> String {
    let flat = path.replace("[]", "_0").replace(['.', '<', '>'], "_").replace("__", "_");
    format!("{PREFIX}{}", flat.trim_end_matches('_').to_ascii_uppercase())
}

#[test]
fn every_row_of_the_registry_is_reachable_from_its_variable() {
    let table = patterns();
    let mut reached = 0;
    for key in keys::all().filter(|key| key.section() != "paths") {
        if matches!(key.kind, keys::Kind::Records) || key.path.matches('<').count() > 1 {
            continue;
        }
        // Only a row with a placeholder in its path has a name to fill in: `onvif.name` is a key.
        let name = if key.is_any_name() || key.path.contains('<') {
            let name = variable_of(key.path).replace("_NAME_", "_X_").replace("_MODULE", "_X").replace("_NAME", "_X");
            name.replace("_X", "_PROBE")
        } else {
            variable_of(key.path)
        };
        let rest = name.strip_prefix(PREFIX).unwrap_or(&name);
        let Ok(Some(found)) = resolve(&table, rest) else {
            // A section with keys of its own (`rtsp.client`) is not a key.
            assert!(matches!(key.kind, keys::Kind::Section), "{} has no variable ({name})", key.path);
            continue;
        };
        let dotted = found.path.join(".");
        let want = key
            .path
            .split("[]")
            .next()
            .unwrap_or_default()
            .replace("<name>", "probe")
            .replace("<module>", "probe")
            .replace("<NAME>", "PROBE");
        assert!(
            dotted.eq_ignore_ascii_case(&want) || dotted.starts_with(&want.to_ascii_lowercase()),
            "{} -> {dotted}",
            key.path
        );
        reached += 1;
    }
    assert!(reached > 100, "only {reached} rows reached");
}

#[test]
fn the_environment_beats_every_source_and_says_so() {
    let layers = [
        Layer::Inline("{api: {listen: '127.0.0.1:1', allow_unauthenticated: true}, log: {level: warn}}".into()),
        Layer::of_argument("log.level=debug").unwrap_or_else(|e| panic!("{e}")),
    ];
    let vars = env(&[("OXRTC_API_LISTEN", "127.0.0.1:2"), ("OXRTC_STREAMS_CAM", "rtsp://10.0.0.5/x")]);
    let loaded = load_layers_tree_with(&layers, &vars).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(loaded.config.api.listen, "127.0.0.1:2");
    assert_eq!(loaded.config.log.level, "debug", "a key the environment leaves alone keeps its source");
    assert_eq!(loaded.config.streams, vec![("cam".to_owned(), vec!["rtsp://10.0.0.5/x".to_owned()])]);
    let listen = loaded.provenance.source_of("api.listen").and_then(|n| loaded.sources.get(n - 1));
    assert_eq!(listen.map(String::as_str), Some("env OXRTC_API_LISTEN"));
}

#[test]
fn a_configuration_made_only_of_the_environment_starts() {
    let vars = env(&[
        ("OXRTC_API_LISTEN", "127.0.0.1:0"),
        ("OXRTC_API_USERNAME", "admin"),
        ("OXRTC_API_PASSWORD", "a-long-enough-password"),
        ("OXRTC_STREAMS_CAM", "rtsp://10.0.0.5/x"),
    ]);
    let loaded = load_layers_tree_with(&[], &vars).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(loaded.config.api.password.as_deref(), Some("a-long-enough-password"));
    assert_eq!(loaded.sources.len(), 4);
}

#[test]
fn one_file_with_no_variable_is_read_as_it_always_was() {
    let loaded =
        load_layers_tree_with(&[Layer::Inline("{log: {level: warn}}".into())], &[]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(loaded.config.log.level, "warn");
    assert_eq!(loaded.sources.len(), 1);
}

#[test]
fn a_bad_value_stops_the_load_with_the_variable_named() {
    let vars = env(&[("OXRTC_HLS_SEGMENT_MS", "5")]);
    let said = load_layers_tree_with(&[Layer::Inline("{}".into())], &vars).map(|_| String::new()).unwrap_or_else(plain);
    assert_eq!(said, "OXRTC_HLS_SEGMENT_MS: expected a whole number of milliseconds from 200 to 10000");
}

#[test]
fn a_credential_the_environment_sets_is_hidden_from_every_log() {
    // `metrics.token` is a credential the typed configuration's own list of secrets does not
    // carry: the variable itself must register it (D186, point 5).
    let token = "env-metrics-token-ky3-review-9f2c";
    let vars =
        env(&[("OXRTC_METRICS_TOKEN", token), ("OXRTC_PATHS_CAM_SRTREADPASSPHRASE", "env-srt-passphrase-ky3-review")]);
    load_layers_tree_with(&[Layer::Inline("{}".into())], &vars).unwrap_or_else(|e| panic!("{e}"));
    let line = format!("config: bad value {token} and env-srt-passphrase-ky3-review");
    let shown = oxrtc_core::secret_values::scrub_values(&line);
    assert!(!shown.contains(token), "{shown}");
    assert!(!shown.contains("env-srt-passphrase-ky3-review"), "{shown}");
}
