use std::time::Duration;

use oxrtc_core::{Codec, GapCause, GapText, MediaKind, TrackInfo};

use super::super::{Config, ConfigError};
use super::*;

fn parsed(yaml: &str) -> Result<(Config, Vec<String>), ConfigError> {
    super::super::parse(yaml)
}

fn section(yaml: &str) -> AlwaysSection {
    let (config, said) = parsed(yaml).unwrap_or_else(|e| panic!("{yaml}: {e}"));
    assert!(said.is_empty(), "{said:?}");
    config.always_available
}

fn gap(yaml: &str, stream: &str) -> Arc<GapConfig> {
    section(yaml).load().unwrap().gap_config(stream).unwrap_or_else(|| panic!("{stream} has no slate"))
}

fn refusal(yaml: &str) -> String {
    parsed(yaml).expect_err(yaml).to_string()
}

#[test]
fn an_absent_or_empty_section_is_off_and_a_stream_without_an_entry_has_no_slate() {
    assert!(!section("").is_on());
    assert!(!section("always_available:\n").is_on());
    assert!(!section("always_available:\n  after_ms: 100\n").is_on());
    let on = section("always_available:\n  streams: [garden]\n");
    assert!(on.is_on());
    assert!(on.options_for("garden").is_some());
    assert!(on.options_for("porch").is_none());
    assert!(on.load().unwrap().gap_config("porch").is_none());
}

#[test]
fn a_listed_stream_with_no_key_gets_the_contracts_defaults() {
    assert_eq!(*gap("always_available:\n  streams: garden\n", "garden"), GapConfig::default());
}

#[test]
fn the_three_forms_of_streams_name_the_same_streams() {
    for yaml in [
        "always_available:\n  streams: [garden, porch]\n",
        "always_available:\n  streams:\n    garden:\n    porch: {}\n",
    ] {
        let s = section(yaml);
        assert!(s.options_for("garden").is_some() && s.options_for("porch").is_some(), "{yaml}");
        assert!(s.options_for("drive").is_none(), "{yaml}");
    }
    let all = section("always_available:\n  streams: \"*\"\n");
    assert!(all.options_for("anything").is_some());
    assert_eq!(all.entries[0].selector, Selector::All);
    let mixed = section("always_available:\n  streams: [\"*\", garden]\n");
    assert_eq!(mixed.entries.len(), 2);
}

#[test]
fn a_name_wins_over_the_star_and_overrides_the_sections_keys_one_by_one() {
    let yaml = "always_available:\n  after_ms: 800\n  hold: true\n  text: { offline: BACK SOON }\n  streams:\n    \"*\":\n      \
                after_ms: 100\n    garden:\n      hold: false\n      text: { forced: MAINTENANCE }\n";
    let garden = section(yaml).options_for("garden").unwrap();
    assert_eq!(garden.after_ms, Some(800), "the `*` entry does not apply to a stream with its own");
    assert_eq!(garden.hold, Some(false));
    assert_eq!(garden.text.away.as_deref(), Some("BACK SOON"));
    assert_eq!(garden.text.forced.as_deref(), Some("MAINTENANCE"));
    let other = section(yaml).options_for("porch").unwrap();
    assert_eq!((other.after_ms, other.hold), (Some(100), Some(true)));
}

#[test]
fn every_key_reaches_the_gap_config() {
    let config = gap(
        "always_available:\n  streams: garden\n  after_ms: 300\n  connect_ms: 0\n  quiet_ms: 4000\n  min_ms: 2500\n  \
         hold: true\n  recorded: true\n  codec: h265\n  width: 640\n  height: 360\n  fps: 5\n  clock: false\n  \
         background: \"#102030\"\n  foreground: \"#FFEEDD\"\n  max_active: 7\n  text:\n    connecting: WAIT\n    \
         offline: GONE\n    refused: LOGIN\n    failed: BROKEN\n    forced: MAINTENANCE\n",
        "garden",
    );
    assert_eq!(config.after, Duration::from_millis(300));
    assert_eq!(config.connect, Duration::ZERO);
    assert_eq!(config.quiet, Some(Duration::from_secs(4)));
    assert_eq!(config.min_slate, Duration::from_millis(2500));
    assert!(config.hold && config.recorded && !config.clock);
    assert_eq!(config.codec, Some(Codec::H265));
    assert_eq!((config.width, config.height, config.fps), (640, 360, Some(5)));
    assert_eq!((config.background, config.foreground), ([0x10, 0x20, 0x30], [0xff, 0xee, 0xdd]));
    assert_eq!(config.max_active, 7);
    let text = GapText {
        connecting: Some("WAIT".into()),
        away: Some("GONE".into()),
        refused: Some("LOGIN".into()),
        failed: Some("BROKEN".into()),
        forced: Some("MAINTENANCE".into()),
    };
    assert_eq!(config.text, text);
    config.check().unwrap();
}

#[test]
fn one_sentence_is_the_text_of_every_cause_and_away_is_offline() {
    let one = gap("always_available:\n  streams: g\n  text: BE RIGHT BACK\n", "g").text.clone();
    assert!(oxrtc_core::GapCause::ALL.into_iter().all(|c| one.of(c) == Some("BE RIGHT BACK")));
    let aliased = gap("always_available:\n  streams: g\n  text: { away: X }\n", "g").text.clone();
    assert_eq!(aliased.away.as_deref(), Some("X"));
}

#[test]
fn the_codec_same_is_the_sources_and_an_override_can_say_it_again() {
    assert_eq!(gap("always_available:\n  streams: g\n  codec: same\n", "g").codec, None);
    let yaml = "always_available:\n  codec: jpeg\n  streams:\n    g:\n      codec: same\n    h:\n";
    assert_eq!(gap(yaml, "g").codec, None);
    assert_eq!(gap(yaml, "h").codec, Some(Codec::Jpeg));
}

#[test]
fn a_value_out_of_range_or_of_the_wrong_shape_is_refused_naming_the_key_and_never_the_value() {
    let cases = [
        ("after_ms: 600001", "always_available.after_ms: expected a whole number from 0 to 600000"),
        ("after_ms: -1", "always_available.after_ms"),
        ("connect_ms: soon", "always_available.connect_ms"),
        ("quiet_ms: 499", "always_available.quiet_ms: expected a whole number from 500 to 600000"),
        ("min_ms: 1.5", "always_available.min_ms"),
        ("hold: yes please", "always_available.hold: expected true or false"),
        ("recorded: 1", "always_available.recorded"),
        ("clock: [true]", "always_available.clock"),
        ("codec: vp8", "always_available.codec: expected same, h264, h265 or jpeg"),
        ("codec: [h264]", "always_available.codec"),
        ("width: 15", "always_available.width: expected a whole number from 16 to 8192"),
        ("width: 8193", "always_available.width"),
        ("height: 4321", "always_available.height: expected a whole number from 16 to 4320"),
        ("fps: 0", "always_available.fps: expected a whole number from 1 to 30"),
        ("fps: 31", "always_available.fps"),
        ("background: red", "always_available.background: expected a colour as #rrggbb"),
        ("foreground: \"#12345\"", "always_available.foreground"),
        ("foreground: \"#gggggg\"", "always_available.foreground"),
        ("background: 5", "always_available.background"),
        ("max_active: 0", "always_available.max_active: expected a whole number from 1 to 1024"),
        ("max_active: 1025", "always_available.max_active"),
        ("file: \"\"", "always_available.file"),
        ("image: [a]", "always_available.image"),
        ("text: [a]", "always_available.text"),
    ];
    for (line, expected) in cases {
        let error = refusal(&format!("always_available:\n  {line}\n"));
        assert!(error.contains(expected), "{line}: {error}");
        assert!(error.starts_with("invalid configuration: "), "{error}");
        let value = line.split_once(": ").unwrap().1.trim_matches(|c| c == '"' || c == '#');
        if value.len() > 2 && value.chars().all(|c| c.is_ascii_alphanumeric()) {
            assert!(!error.contains(value), "the value is named: {error}");
        }
    }
}

#[test]
fn a_text_is_bounded_and_the_error_never_quotes_it() {
    let long = "S".repeat(257);
    let error = refusal(&format!("always_available:\n  text: {long}\n"));
    assert!(error.contains("always_available.text: expected a text of at most 256 bytes"), "{error}");
    assert!(!error.contains(&long));
    let error = refusal(&format!("always_available:\n  text:\n    forced: {long}\n"));
    assert!(error.contains("always_available.text.forced"), "{error}");
    parsed(&format!("always_available:\n  text: {}\n", "S".repeat(256))).unwrap();
}

#[test]
fn an_unknown_key_is_warned_about_and_a_section_key_in_a_stream_is_refused() {
    let (_, said) = parsed("always_available:\n  volume: 3\n  text: { sparkle: 1 }\n").unwrap();
    assert_eq!(
        said,
        vec![
            "unknown key always_available.volume ignored".to_owned(),
            "unknown key always_available.text.sparkle ignored".to_owned()
        ]
    );
    let (_, said) = parsed("always_available:\n  streams:\n    g:\n      volume: 3\n").unwrap();
    assert_eq!(said, vec!["unknown key always_available.streams.g.volume ignored".to_owned()]);
    for key in ["max_active: 3", "streams: [x]"] {
        let error = refusal(&format!("always_available:\n  streams:\n    g:\n      {key}\n"));
        assert!(error.contains("always_available.streams.g."), "{error}");
        assert!(error.contains("a key of the section, not of one stream"), "{error}");
    }
}

#[test]
fn a_stream_selector_is_a_name_of_the_rule_or_a_star() {
    for bad in ["a?b", "a#b", "a\\\\b", "..", "/a", "", "_publish/x", &"a".repeat(257)] {
        let error = refusal(&format!("always_available:\n  streams: [\"{bad}\"]\n"));
        assert!(error.contains("always_available.streams[0]: expected a stream name"), "{error}");
        assert!(!error.contains("_publish"), "{error}");
        let error = refusal(&format!("always_available:\n  streams:\n    \"{bad}\":\n"));
        assert!(error.contains("always_available.streams: expected a stream name"), "{error}");
    }
    // the rule of every stream name: go2rtc's freedom, 256 bytes
    parsed(&format!(
        "always_available:\n  streams: [{}, a.b-c_d, \"has space\", a/b, \"caf\u{e9}\"]\n",
        "a".repeat(256)
    ))
    .unwrap();
    assert!(refusal("always_available:\n  streams: [1]\n").contains("always_available.streams[0]"));
    assert!(refusal("always_available:\n  streams: 3\n").contains("always_available.streams"));
    assert!(refusal("always_available:\n  streams: [a, a]\n").contains("a stream is listed twice"));
    assert!(
        refusal("always_available:\n  streams:\n    g: 3\n").contains("always_available.streams.g: expected a map")
    );
}

#[test]
fn the_entries_are_bounded() {
    let many: String = (0..=MAX_ENTRIES).map(|i| format!("  - s{i}\n")).collect();
    let error = refusal(&format!("always_available:\n  streams:\n{many}"));
    assert!(error.contains("at most 4096 entries"), "{error}");
}

/// A `~pattern` is the `paths:` table's matcher: Go's syntax, bounded, matching
/// anywhere in the name. An exact name wins over a pattern, a pattern over `*`.
#[test]
fn a_pattern_selects_streams_by_the_paths_matcher() {
    let section = parsed("always_available:\n  streams:\n    \"~^cam\\\\d+$\":\n      text: PATTERN\n    cam1:\n      text: NAMED\n    \"*\":\n      text: ANY\n")
        .unwrap()
        .0
        .always_available;
    let text = |name: &str| section.options_for(name).and_then(|o| o.text.of(GapCause::Away).map(str::to_owned));
    assert_eq!(text("cam1").as_deref(), Some("NAMED"));
    assert_eq!(text("cam22").as_deref(), Some("PATTERN"));
    assert_eq!(text("camera").as_deref(), Some("ANY"));
    let only = parsed("always_available:\n  streams: [\"~^cam\"]\n").unwrap().0.always_available;
    assert!(only.options_for("cam9").is_some());
    assert!(only.options_for("porch").is_none());
}

#[test]
fn a_pattern_that_does_not_compile_is_refused_without_its_text() {
    for yaml in [
        "always_available:\n  streams: [\"~(unclosed\"]\n",
        "always_available:\n  streams:\n    \"~(unclosed\":\n",
        "always_available:\n  streams: [\"~\"]\n",
        "always_available:\n  streams: [\"~a**\"]\n",
    ] {
        let error = refusal(yaml);
        assert!(error.contains("always_available.streams"), "{error}");
        assert!(!error.contains("unclosed"), "{error}");
    }
}

#[test]
fn mediamtxs_track_spellings_are_read_with_its_constraints() {
    let config = gap(
        "always_available:\n  streams: g\n  tracks:\n    - { codec: H264 }\n    - { codec: MPEG4Audio, sampleRate: 48000, channelCount: 2 }\n    \
         - { codec: G711, muLaw: true, sampleRate: 8000, channelCount: 1 }\n    - { codec: G711, sampleRate: 16000, channelCount: 1 }\n    \
         - { codec: LPCM, sampleRate: 44100, channelCount: 2 }\n    - { codec: Opus }\n",
        "g",
    );
    assert_eq!(
        config.tracks.clone().unwrap(),
        vec![
            TrackInfo::video(Codec::H264),
            TrackInfo::audio(Codec::Aac, 48000, 2),
            TrackInfo::audio(Codec::Pcmu, 8000, 1),
            TrackInfo::audio(Codec::Pcma, 16000, 1),
            TrackInfo::audio(Codec::L16, 44100, 2),
            TrackInfo::audio(Codec::Opus, 48000, 2),
        ]
    );
}

#[test]
fn oxrtcs_own_track_spellings_and_their_defaults() {
    let tracks =
        |list: &str| gap(&format!("always_available:\n  streams: g\n  tracks: {list}\n"), "g").tracks.clone().unwrap();
    assert_eq!(tracks("[h265, pcma]"), vec![TrackInfo::video(Codec::H265), TrackInfo::audio(Codec::Pcma, 8000, 1)]);
    assert_eq!(tracks("[jpeg, pcmu]")[1], TrackInfo::audio(Codec::Pcmu, 8000, 1));
    assert_eq!(tracks("[{codec: aac, sample_rate: 22050, channels: 1}]")[0], TrackInfo::audio(Codec::Aac, 22050, 1));
    assert_eq!(tracks("[{codec: l16, sample_rate: 8000, channels: 1}]")[0], TrackInfo::audio(Codec::L16, 8000, 1));
    assert_eq!(tracks("[av1]")[0].kind, MediaKind::Video);
    assert_eq!(tracks("[opus, opus]").len(), 2);
}

#[test]
fn a_track_that_mediamtx_refuses_is_refused_here_naming_its_place() {
    let cases = [
        ("[aac]", "always_available.tracks[0]: expected sample_rate and channels"),
        ("[{codec: aac, sample_rate: 48000}]", "tracks[0]"),
        ("[{codec: aac, channels: 2}]", "tracks[0]"),
        ("[{codec: aac, sample_rate: 22049, channels: 2}]", "at least 22050"),
        ("[{codec: l16, sample_rate: 7999, channels: 1}]", "tracks[0]"),
        ("[l16]", "tracks[0]"),
        ("[{codec: opus, sample_rate: 48000}]", "no sample_rate or channels on opus"),
        ("[{codec: h264, channels: 1}]", "no sample_rate or channels on a video codec"),
        ("[{codec: h264, mu_law: true}]", "mu_law only with the codec g711"),
        ("[h264, mjpeg2]", "tracks[1]"),
        ("[vp8]", "tracks[0]"),
        ("[h264, h265]", "at most one video track"),
        ("[]", "a list of 1 to 8 tracks"),
        ("[opus, opus, opus, opus, opus, opus, opus, opus, opus]", "a list of 1 to 8 tracks"),
        ("h264", "a list of 1 to 8 tracks"),
        ("[{sample_rate: 8000}]", "tracks[0]: expected a codec"),
        ("[{codec: pcma, mood: calm}]", "the keys codec, sample_rate, channels and mu_law"),
        ("[{codec: pcma, channels: 9}]", "tracks[0].channels"),
        ("[{codec: pcma, sample_rate: 7999}]", "tracks[0].sample_rate"),
        ("[3]", "tracks[0]"),
    ];
    for (list, expected) in cases {
        let error = refusal(&format!("always_available:\n  tracks: {list}\n"));
        assert!(error.contains(expected), "{list}: {error}");
    }
}

#[test]
fn file_excludes_tracks_and_image_excludes_both() {
    for (pair, keys) in [
        ("file: a.mp4\n  tracks: [h264]", "always_available.file and always_available.tracks"),
        ("image: a.png\n  tracks: [h264]", "always_available.image and always_available.tracks"),
        ("image: a.png\n  file: a.mp4", "always_available.image and always_available.file"),
    ] {
        let error = refusal(&format!("always_available:\n  {pair}\n"));
        assert!(error.contains(keys) && error.contains("cannot be used together"), "{error}");
    }
    let error = refusal("always_available:\n  streams:\n    g:\n      file: a.mp4\n      tracks: [h264]\n");
    assert!(error.contains("always_available.streams.g.file and always_available.streams.g.tracks"), "{error}");
}

#[test]
fn an_entrys_content_replaces_the_sections_as_one_unit() {
    let yaml = "always_available:\n  tracks: [h264, pcma]\n  streams:\n    g:\n      image: a.png\n    h:\n";
    let s = section(yaml);
    let g = s.options_for("g").unwrap();
    assert!(g.tracks.is_none(), "the section's tracks do not meet an entry's image");
    assert_eq!(g.image.as_deref(), Some(Path::new("a.png")));
    assert_eq!(s.options_for("h").unwrap().tracks.map(|t| t.len()), Some(2));
}

fn files(dir: &Path) -> (PathBuf, PathBuf) {
    let file = dir.join("away.mp4");
    let image = dir.join("away.png");
    std::fs::write(&file, b"\0\0\0\x18ftypisom").unwrap();
    std::fs::write(&image, b"\x89PNG").unwrap();
    (file, image)
}

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "/"))
}

#[test]
fn a_file_and_an_image_are_read_once_at_load_and_reach_the_gap_config() {
    let dir = tempfile::tempdir().unwrap();
    let (file, image) = files(dir.path());
    let yaml = format!(
        "always_available:\n  streams:\n    a:\n      file: {}\n    b:\n      image: {}\n    c:\n",
        quoted(&file),
        quoted(&image)
    );
    let loaded = section(&yaml).load().unwrap();
    let a = loaded.gap_config("a").unwrap();
    assert_eq!(a.file.as_ref().map(|f| (f.name.as_str(), f.bytes.len())), Some(("away.mp4", 12)));
    assert!(a.image.is_none() && a.tracks.is_none());
    assert_eq!(loaded.gap_config("b").unwrap().image.as_deref(), Some(&b"\x89PNG"[..]));
    let c = loaded.gap_config("c").unwrap();
    assert!(c.file.is_none() && c.image.is_none());
    a.check().unwrap();
    // The files may go once read: the loaded section keeps the bytes.
    std::fs::remove_file(&file).unwrap();
    assert!(loaded.gap_config("a").unwrap().file.is_some());
}

#[test]
fn a_missing_empty_oversized_or_misplaced_file_is_refused_naming_the_key_and_not_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().join("secret-name-gone.mp4");
    let load =
        |line: &str| section(&format!("always_available:\n  streams: g\n  {line}\n")).load().unwrap_err().to_string();
    let error = load(&format!("file: {}", quoted(&gone)));
    assert!(error.contains("always_available.file: no such file"), "{error}");
    assert!(!error.contains("secret-name"), "{error}");
    let empty = dir.path().join("empty.png");
    std::fs::write(&empty, b"").unwrap();
    assert!(load(&format!("image: {}", quoted(&empty))).contains("always_available.image: empty"));
    assert!(load(&format!("image: {}", quoted(dir.path()))).contains("always_available.image: not a file"));
    let big = dir.path().join("big.png");
    std::fs::File::create(&big).unwrap().set_len(oxrtc_core::gap::MAX_IMAGE_BYTES as u64 + 1).unwrap();
    assert!(load(&format!("image: {}", quoted(&big))).contains("always_available.image: larger than 16 MiB"));
    let error = section(&format!("always_available:\n  streams:\n    cam:\n      file: {}\n", quoted(&gone)))
        .load()
        .unwrap_err()
        .to_string();
    assert!(error.contains("always_available.streams.cam.file: no such file"), "{error}");
    let exact = dir.path().join("exact.png");
    std::fs::File::create(&exact).unwrap().set_len(oxrtc_core::gap::MAX_IMAGE_BYTES as u64).unwrap();
    assert!(section(&format!("always_available:\n  streams: g\n  image: {}\n", quoted(&exact))).load().is_ok());
}

#[test]
fn the_paths_the_api_may_not_move_are_listed_by_entry() {
    let s = section("always_available:\n  file: /a.mp4\n  streams:\n    g:\n      image: /b.png\n    h:\n");
    assert_eq!(
        s.read_paths(),
        vec![(String::new(), Some(Path::new("/a.mp4")), None), ("g".to_owned(), None, Some(Path::new("/b.png"))),]
    );
    assert!(section("always_available:\n  streams: g\n  hold: true\n").read_paths().is_empty());
}

/// MediaMTX's `alwaysAvailable`, `alwaysAvailableTracks`, `alwaysAvailableFile`
/// and `alwaysAvailableRecorded`, translated by hand, make the same slate.
#[test]
fn a_mediamtx_path_translates_by_hand_to_the_same_gap_config() {
    // paths:
    //   cam:
    //     source: rtsp://camera/stream
    //     alwaysAvailable: yes
    //     alwaysAvailableTracks:
    //       - codec: H264
    //       - codec: MPEG4Audio
    //         sampleRate: 48000
    //         channelCount: 2
    //     alwaysAvailableRecorded: yes
    let tracks = gap(
        "always_available:\n  streams: [cam]\n  recorded: true\n  tracks:\n    - { codec: H264 }\n    - { codec: MPEG4Audio, sampleRate: 48000, channelCount: 2 }\n",
        "cam",
    );
    let expected = GapConfig {
        recorded: true,
        tracks: Some(vec![TrackInfo::video(Codec::H264), TrackInfo::audio(Codec::Aac, 48000, 2)]),
        ..GapConfig::default()
    };
    assert_eq!(*tracks, expected);

    //     alwaysAvailable: yes
    //     alwaysAvailableFile: ./away.mp4
    let dir = tempfile::tempdir().unwrap();
    let (file, _) = files(dir.path());
    let with_file = gap(&format!("always_available:\n  streams: [cam]\n  file: {}\n", quoted(&file)), "cam");
    assert_eq!(with_file.file.as_ref().map(|f| f.bytes.len()), Some(12));
    assert_eq!(GapConfig { file: None, ..(*with_file).clone() }, GapConfig::default());
    assert!(!with_file.recorded, "MediaMTX's alwaysAvailableRecorded is a key of its own, off unless set");
}

#[test]
fn the_keys_list_is_what_the_parser_reads() {
    for name in ALWAYS_KEYS {
        let yaml = format!("always_available:\n  {name}:\n");
        let (_, warned) = parsed(&yaml).unwrap();
        assert!(warned.is_empty(), "{name}: {warned:?}");
    }
    let mut said = Vec::new();
    let mut options = AlwaysOptions::default();
    assert!(!options.key("nope", &Value::Null, "nope", &mut said).unwrap());
}
