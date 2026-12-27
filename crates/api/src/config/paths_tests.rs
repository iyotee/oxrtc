use super::*;
use crate::config::paths_value::{parse_duration, parse_size};
use crate::config::{Config, parse};

fn read(yaml: &str) -> Result<(Config, Vec<String>), ConfigError> {
    parse(yaml)
}

fn refused(yaml: &str) -> String {
    match read(yaml) {
        Ok(_) => panic!("accepted: {yaml}"),
        Err(e) => e.to_string(),
    }
}

fn accepted(yaml: &str) -> Config {
    let (config, warnings) = read(yaml).unwrap_or_else(|e| panic!("{yaml}: {e}"));
    assert!(warnings.is_empty(), "{warnings:?} in {yaml}");
    config
}

fn entry(config: &Config, name: &str) -> PathPartial {
    config.paths.entries.iter().find(|(n, _)| n == name).map(|(_, p)| p.clone()).unwrap_or_else(|| panic!("no {name}"))
}

#[test]
fn every_default_of_the_table_parses_as_its_own_kind() {
    let mut seen = std::collections::BTreeSet::new();
    for spec in paths_keys::KEYS {
        assert!(seen.insert(spec.name), "{} twice", spec.name);
        let value = match spec.kind {
            Kind::Int
            | Kind::Uint
            | Kind::Float
            | Kind::Uints
            | Kind::Floats
            | Kind::Networks
            | Kind::Strings
            | Kind::Forward
            | Kind::Tracks => serde_norway::from_str::<Value>(spec.default).unwrap(),
            _ => Value::String(spec.default.to_owned()),
        };
        parse_value(spec.kind, &value, spec.name).unwrap_or_else(|e| panic!("{}: {e}", spec.name));
        match spec.deprecated {
            Deprecated::ReplacedBy(new) | Deprecated::Inverted(new) => {
                assert!(paths_keys::spec(new).is_some(), "{} -> {new}", spec.name)
            }
            _ => {}
        }
    }
    assert!(paths_keys::KEYS.len() >= 115, "{} keys", paths_keys::KEYS.len());
}

#[test]
fn mediamtxs_defaults_are_the_tables() {
    let d = |key: &str| effective(&PathPartial::default(), &PathPartial::default(), key);
    assert_eq!(d("source"), PathValue::Text("publisher".into()));
    assert_eq!(d("sourceOnDemandCloseAfter"), PathValue::Duration(10_000_000_000));
    assert_eq!(d("recordMaxPartSize"), PathValue::Size(50 * 1024 * 1024));
    assert_eq!(d("recordSegmentDuration"), PathValue::Duration(3_600_000_000_000));
    assert_eq!(d("recordDeleteAfter"), PathValue::Duration(86_400_000_000_000));
    assert_eq!(d("rtspUDPSourcePortRange"), PathValue::Uints(vec![32768, 60999]));
    assert_eq!(d("overridePublisher"), PathValue::Bool(true));
    assert_eq!(d("alwaysAvailableRecorded"), PathValue::Bool(true));
}

#[test]
fn an_empty_entry_is_all_defaults_and_a_missing_section_is_none() {
    let config = accepted("paths:\n  all_others:\n  cam1:\n  live/cam2: {}\n");
    assert_eq!(config.paths.entries.len(), 3);
    assert!(config.paths.entries.iter().all(|(_, p)| p.is_empty()));
    assert!(accepted("pathDefaults:\n").paths.defaults.is_empty());
    assert!(accepted("api:\n  listen: ':0'\n").paths.entries.is_empty());
}

#[test]
fn the_boolean_words_are_the_yaml_one_one_ones_in_their_three_spellings() {
    for word in ["yes", "Yes", "YES", "on", "On", "ON", "true", "True", "TRUE"] {
        let config = accepted(&format!("paths:\n  a:\n    record: {word}\n"));
        assert_eq!(entry(&config, "a").get("record"), Some(&PathValue::Bool(true)), "{word}");
    }
    for word in ["no", "No", "NO", "off", "Off", "OFF", "false", "False", "FALSE"] {
        let config = accepted(&format!("paths:\n  a:\n    record: {word}\n"));
        assert_eq!(entry(&config, "a").get("record"), Some(&PathValue::Bool(false)), "{word}");
    }
    for word in ["y", "n", "1", "0", "maybe", "tRuE", "\"true\"", "[yes]", "{}"] {
        let said = refused(&format!("paths:\n  a:\n    record: {word}\n"));
        assert!(said.contains("paths.a.record") && said.contains("a boolean"), "{word}: {said}");
    }
}

#[test]
fn a_duration_is_a_string_with_go_units_and_days() {
    let ns = |text: &str| -> Result<i64, ConfigError> { parse_duration(&Value::String(text.into()), "k") };
    assert_eq!(ns("10s").unwrap(), 10_000_000_000);
    assert_eq!(ns("1d").unwrap(), 86_400_000_000_000);
    assert_eq!(ns("1d2h").unwrap(), 93_600_000_000_000);
    assert_eq!(ns("-1d").unwrap(), -86_400_000_000_000);
    assert_eq!(ns("-1d2h").unwrap(), -93_600_000_000_000);
    assert_eq!(ns("90m").unwrap(), 5_400_000_000_000);
    assert_eq!(ns("1h30m").unwrap(), 5_400_000_000_000);
    assert_eq!(ns("1.5s").unwrap(), 1_500_000_000);
    assert_eq!(ns("1500ms").unwrap(), 1_500_000_000);
    assert_eq!(ns(".5s").unwrap(), 500_000_000);
    assert_eq!(ns("0").unwrap(), 0);
    assert_eq!(ns("").unwrap(), 0);
    assert_eq!(ns("2us").unwrap(), 2_000);
    for bad in ["1.5d", "1D", "5 s", "10", "s", "-", "1h-1m", "1x", "99999999999h", "1d1d"] {
        assert!(ns(bad).is_err(), "{bad}");
    }
    let said = refused("paths:\n  a:\n    sourceOnDemandCloseAfter: 10\n");
    assert!(said.contains("paths.a.sourceOnDemandCloseAfter") && said.contains("bare number"), "{said}");
}

#[test]
fn a_size_is_a_number_then_a_unit() {
    let size = |text: &str| parse_size(&Value::String(text.into()), "k");
    assert_eq!(size("50M").unwrap(), 50 * 1024 * 1024);
    assert_eq!(size("3GB").unwrap(), 3 * 1024 * 1024 * 1024);
    assert_eq!(size("3gb").unwrap(), 3 * 1024 * 1024 * 1024);
    assert_eq!(size("1.5G").unwrap(), 1_610_612_736);
    assert_eq!(size("5B").unwrap(), 5);
    assert_eq!(size("5KiB").unwrap(), 5 * 1024);
    assert_eq!(size(" 5T ").unwrap(), 5 * 1024 * 1024 * 1024 * 1024);
    // MediaMTX 1.21.3 reads the petabyte and the exabyte too (`1PB`, `0.5E`), measured on the binary.
    assert_eq!(size("1P").unwrap(), 1 << 50);
    assert_eq!(size("1PiB").unwrap(), 1 << 50);
    assert_eq!(size("0.5E").unwrap(), 1 << 59);
    assert_eq!(size("7EB").unwrap(), 7 << 60);
    assert!(size("8E").is_err(), "2^63 bytes and more are refused, where MediaMTX wraps (D141)");
    for bad in ["100", "10 M", "-5M", "5X", "M", "", "1e3M", "99999999999T", "nanM"] {
        assert!(size(bad).is_err(), "{bad}");
    }
    assert!(parse_size(&Value::from(100), "k").is_err());
}

#[test]
fn numbers_are_numbers_and_quoted_numbers_are_not() {
    let config = accepted("paths:\n  a:\n    maxReaders: 3.0\n  b:\n    maxReaders: 0x10\n");
    assert_eq!(entry(&config, "a").get("maxReaders"), Some(&PathValue::Int(3)));
    assert_eq!(entry(&config, "b").get("maxReaders"), Some(&PathValue::Int(16)));
    for yaml in [
        "maxReaders: 1.5",
        "maxReaders: \"3\"",
        "rpiCameraWidth: -1",
        "rpiCameraFPS: x",
        "source: 3",
        "source: yes",
        "rtspScale: 2",
    ] {
        refused(&format!("paths:\n  a:\n    {yaml}\n"));
    }
}

#[test]
fn an_unknown_key_is_refused_with_the_closest_one_named() {
    let said = refused("paths:\n  cam1:\n    maxReader: 1\n");
    assert!(
        said.contains("unknown key 'maxReader' in paths.cam1") && said.contains("did you mean 'maxReaders'?"),
        "{said}"
    );
    let said = refused("pathDefaults:\n  recordd: yes\n");
    assert!(said.contains("pathDefaults") && said.contains("'record'"), "{said}");
    let said = refused("paths:\n  cam1:\n    nosuchkey: 1\n");
    assert!(said.contains("unknown key 'nosuchkey'") && !said.contains("did you mean"), "{said}");
    assert_eq!(paths_keys::closest("frobnicate"), None);
    assert_eq!(paths_keys::closest("runOnreadRestart"), Some("runOnReadRestart"));
}

#[test]
fn a_key_given_twice_is_refused() {
    for yaml in [
        "paths:\n  a:\n    record: yes\n    record: no\n",
        "paths:\n  a:\n  a:\n",
        "pathDefaults:\n  record: yes\n  record: no\n",
    ] {
        refused(yaml);
    }
}

#[test]
fn the_shape_of_each_section_is_checked() {
    for yaml in
        ["paths: 3\n", "paths: []\n", "paths:\n  - a\n", "paths:\n  a: 3\n", "paths:\n  a: [1]\n", "pathDefaults: 3\n"]
    {
        refused(yaml);
    }
}

#[test]
fn a_name_follows_mediamtxs_grammar_and_one_alias_only() {
    for name in ["cam1", "live/cam1", "a.b-c_d", "CAM", "x/y/z"] {
        accepted(&format!("paths:\n  {name}:\n"));
    }
    for (name, rule) in [
        ("a b", "can contain only alphanumeric characters, underscore, dot, minus, slash"),
        ("/a", "can't begin with a slash"),
        ("a/", "can't end with a slash"),
        ("a/../b", "can't contain dot path segments"),
        ("\"\u{fc}\"", "can contain only"),
    ] {
        let said = refused(&format!("paths:\n  {name}:\n"));
        assert!(said.contains("invalid path name") && said.contains(rule), "{name}: {said}");
    }
    for pair in [("all", "all_others"), ("all", "'~^.*$'"), ("all_others", "'~^.*$'")] {
        let said = refused(&format!("paths:\n  {}:\n  {}:\n", pair.0, pair.1));
        assert!(said.contains("all_others, all and '~^.*$' are aliases"), "{said}");
    }
    accepted("paths:\n  '~^cam(\\d+)$':\n    source: rtsp://h/$G1\n    sourceOnDemand: yes\n  all_others:\n");
}

#[test]
fn mediamtxs_cross_key_refusals_use_its_words() {
    let regex_static = "a path with a regular expression (or path 'all_others') and a static source must have 'sourceOnDemand' set to true";
    for (yaml, words) in [
        ("paths:\n  '~^a$':\n    source: rtsp://h/x\n", regex_static),
        ("paths:\n  all_others:\n    source: rtsp://h/x\n", regex_static),
        (
            "paths:\n  '~^a$':\n    alwaysAvailable: yes\n",
            "'alwaysAvailable' cannot be used in a path with a regular expression (or path 'all_others')",
        ),
        ("paths:\n  '~^a$':\n    runOnInit: x\n", "does not support option 'runOnInit'; use another path"),
        ("paths:\n  a:\n    sourceRedirect: /b\n", "'sourceRedirect' is useless when source is not 'redirect'"),
        ("paths:\n  a:\n    sourceOnDemand: yes\n", "'sourceOnDemand' is useless when source is 'publisher'"),
        (
            "paths:\n  a:\n    source: rtsp://h/x\n    runOnDemand: x\n",
            "'runOnDemand' and 'runOnUnDemand' can be used only when source is 'publisher'",
        ),
        ("paths:\n  a:\n    recordPath: ./rec/%Y\n", "'recordPath' must contain %path"),
        ("paths:\n  a:\n    recordPath: ./rec/%path\n", "'recordPath' must contain either %s or %Y %m %d %H %M %S"),
        (
            "paths:\n  a:\n    recordDeleteAfter: 30m\n",
            "'recordDeleteAfter' cannot be lower than 'recordSegmentDuration'",
        ),
        (
            "paths:\n  a:\n    recordSegmentDuration: 25h\n    recordDeleteAfter: 0s\n",
            "maximum segment duration is 1 day",
        ),
        ("paths:\n  a:\n    source: redirect\n", "source redirect must be filled"),
        ("paths:\n  a:\n    source: nonsense\n", "invalid source"),
        (
            "paths:\n  a:\n    srtPublishPassphrase: short\n",
            "invalid 'srtPublishPassphrase': must be between 10 and 79 characters",
        ),
        ("paths:\n  a:\n    source: udp://127.0.0.1\n", "is missing the port"),
        ("paths:\n  a:\n    source: udp+rtp://127.0.0.1:5000\n", "`rtpSDP` was not provided"),
        ("paths:\n  a:\n    source: rtsp://user@h/x\n", "username was provided but password is missing"),
        ("paths:\n  a:\n    source: rtsp://:pw@h/x\n", "password was provided but username is missing"),
        ("paths:\n  a:\n    alwaysAvailable: yes\n", "'alwaysAvailableTracks' must contain at least one track"),
        ("paths:\n  a:\n    forward:\n      - dest: ftp://h/x\n", "unsupported scheme 'ftp'"),
        ("paths:\n  a:\n    forward:\n      - destFingerprint: x\n", "destination is empty"),
    ] {
        let said = refused(yaml);
        assert!(said.contains(words), "{yaml}: {said}");
    }
    accepted("paths:\n  a:\n    source: rtsp://user:@h/x\n  b:\n    source: rtsp://h:$G1/x\n");
    accepted("paths:\n  a:\n    source: udp+rtp://127.0.0.1:5000\n    rtpSDP: v=0\n");
}

#[test]
fn the_rules_read_the_merged_settings_of_defaults_and_entry() {
    let said = refused("pathDefaults:\n  recordPath: ./rec/%Y\npaths:\n  a:\n");
    assert!(said.contains("must contain %path"), "{said}");
    accepted("pathDefaults:\n  recordPath: ./rec/%path/%s\npaths:\n  a:\n");
    accepted("pathDefaults:\n  source: rtsp://h/x\n  sourceOnDemand: yes\npaths:\n  '~^a$':\n");
    // Defaults alone are not validated: MediaMTX validates each merged path.
    accepted("pathDefaults:\n  recordPath: ./rec/%Y\n");
}

#[test]
fn the_deprecated_keys_are_accepted_with_mediamtxs_warnings() {
    let (config, warnings) = read(
        "paths:\n  a:\n    runOnReady: x\n    runOnReadyRestart: yes\n    runOnNotReady: y\n    playback: yes\n    fallback: /b\n    sourceProtocol: tcp\n    disablePublisherOverride: yes\n  b:\n",
    )
    .unwrap();
    assert_eq!(entry(&config, "a").len(), 7);
    let said = warnings.join("\n");
    for words in [
        "parameter 'runOnReady' is deprecated and has been replaced with 'runOnAvailable'",
        "parameter 'runOnReadyRestart' is deprecated and has been replaced with 'runOnAvailableRestart'",
        "parameter 'runOnNotReady' is deprecated and has been replaced with 'runOnUnavailable'",
        "parameter 'playback' is deprecated and has no effect",
        "the 'fallback' feature is deprecated, use 'alwaysAvailable' instead",
        "parameter 'sourceProtocol' is deprecated and has been replaced with 'rtspTransport'",
        "parameter 'disablePublisherOverride' is deprecated and has been replaced with 'overridePublisher'",
    ] {
        assert!(said.contains(words), "{words} not in {said}");
    }
}

#[test]
fn oxrtcs_own_keys_and_the_lists_are_read() {
    let config = accepted(
        "paths:\n  a:\n    sources: [rtsp://h/a, 'ffmpeg:x']\n    allowCaptureInHost: yes\n    captureHosts: [10.0.0.0/8]\n    maxDynamic: 4\n    forward:\n      - dest: rtmp://h/live/$MTX_PATH\n        whipBearerToken: t\n    publishIPs: [10.0.0.0/8, 127.0.0.1, '::1']\n    rtspUDPSourcePortRange: [1000, 2000]\n    alwaysAvailableTracks:\n      - codec: H264\n      - codec: G711\n        sampleRate: 8000\n        channelCount: 1\n        muLaw: yes\n",
    );
    let a = entry(&config, "a");
    assert_eq!(a.get("maxDynamic"), Some(&PathValue::Int(4)));
    assert!(matches!(a.get("sources"), Some(PathValue::Strings(v)) if v.len() == 2));
    assert!(matches!(a.get("forward"), Some(PathValue::Records(v)) if v.len() == 1));
    assert!(matches!(a.get("alwaysAvailableTracks"), Some(PathValue::Records(v)) if v.len() == 2));
    for bad in [
        "publishIPs: [999.0.0.0/8]",
        "publishIPs: 10.0.0.0/8",
        "alwaysAvailableTracks: [{codec: H264, sampleRate: 8000}]",
        "alwaysAvailableTracks: [{codec: G711, sampleRate: 4000, channelCount: 1}]",
        "alwaysAvailableTracks: [{codec: Nope}]",
        "forward: [{dest: x, nosuch: 1}]",
        "forward: [{dest: x, moqTransport: tcp}]",
        "moqTransport: tcp",
        "recordFormat: mp4",
        "rtspTransport: sctp",
        "rtspRangeType: utc",
        "publishUser: 'not valid!?'",
        "publishPass: 'sha256:%%%'",
    ] {
        refused(&format!("paths:\n  a:\n    {bad}\n"));
    }
    accepted(
        "paths:\n  a:\n    readUser: sha256:abc+/=\n    readPass: 'argon2:$argon2id$v=19$m=1,t=1,p=1$c2FsdA$aGFzaA'\n",
    );
    let said = refused("paths:\n  a:\n    source: rtsp://h/x\n    sources: [rtsp://h/y]\n");
    assert!(said.contains("'source' and 'sources' cannot be used together"), "{said}");
}

#[test]
fn the_limits_are_each_hit() {
    let many: String = (0..=MAX_PATH_ENTRIES).map(|i| format!("  c{i}:\n")).collect();
    assert!(refused(&format!("paths:\n{many}")).contains("at most 1024 entries"));
    let forwards: String = (0..=32).map(|i| format!("      - dest: rtmp://h/{i}\n")).collect();
    assert!(refused(&format!("paths:\n  a:\n    forward:\n{forwards}")).contains("at most 32 items"));
    let tracks: String = (0..=64).map(|_| "      - codec: H264\n".to_owned()).collect();
    assert!(refused(&format!("paths:\n  a:\n    alwaysAvailableTracks:\n{tracks}")).contains("at most 64 items"));
    let sources: String = (0..=8).map(|i| format!("rtsp://h/{i}, ")).collect();
    assert!(refused(&format!("paths:\n  a:\n    sources: [{sources}]\n")).contains("at most 8 items"));
    let long = "a".repeat(MAX_PATH_NAME_BYTES + 1);
    let said = refused(&format!("paths:\n  ? {long}\n  :\n"));
    assert!(said.contains("a name or pattern of at most"), "{said}");
}

#[test]
fn the_redacted_word_is_never_a_value_and_secrets_never_print() {
    for yaml in [
        "srtReadPassphrase: '<redacted>'",
        "srtPublishPassphrase: '<redacted>'",
        "whepBearerToken: '<redacted>'",
        "source: 'rtsp://<redacted>:pw@h/x'",
        "source: 'rtsp://u:<redacted>@h/x'",
        "source: 'srt://h:1?streamid=<redacted>'",
        "forward: [{dest: 'rtmp://h/x', whipBearerToken: '<redacted>'}]",
        "forward: [{dest: 'rtmp://<redacted>:p@h/x'}]",
        "publishPass: '<redacted>'",
    ] {
        let said = refused(&format!("paths:\n  a:\n    {yaml}\n"));
        assert!(!said.contains("pw@") && said.contains("paths.a"), "{yaml}: {said}");
    }
    let config = accepted(
        "paths:\n  a:\n    source: rtsp://admin:SECRET-PW@h/x\n    sourceOnDemand: yes\n    whepBearerToken: SECRET-TOKEN\n    srtReadPassphrase: SECRET-PASSPHRASE\n    publishPass: SECRET-PASS\n    forward:\n      - dest: rtmp://u:SECRET-DEST@h/x\n        whipBearerToken: SECRET-WHIP\n    sources: []\n",
    );
    let shown = format!("{:?} {:?}", config.paths, config);
    for secret in ["SECRET-PW", "SECRET-TOKEN", "SECRET-PASSPHRASE", "SECRET-PASS", "SECRET-DEST", "SECRET-WHIP"] {
        assert!(!shown.contains(secret), "{secret} in {shown}");
    }
    assert!(shown.contains("<redacted>"), "{shown}");
}

#[test]
fn an_error_never_holds_a_value() {
    for yaml in [
        "source: SECRET-VALUE",
        "maxReaders: SECRET-VALUE",
        "record: SECRET-VALUE",
        "recordMaxPartSize: SECRET-VALUE",
        "sourceOnDemandCloseAfter: SECRET-VALUE",
        "rtspTransport: SECRET-VALUE",
        "publishIPs: [SECRET-VALUE]",
        "forward: [{dest: SECRET-VALUE}]",
        "alwaysAvailableTracks: [{codec: SECRET-VALUE}]",
        "publishUser: 'SECRET VALUE'",
        "source: 'rtsp://SECRET-VALUE@h/x'",
        "source: 'udp://SECRET-VALUE'",
        "sourceRedirect: SECRET-VALUE\n    source: redirect",
        "fallback: SECRET-VALUE",
    ] {
        let said = refused(&format!("paths:\n  a:\n    {yaml}\n"));
        assert!(!said.contains("SECRET"), "{yaml}: {said}");
    }
}
