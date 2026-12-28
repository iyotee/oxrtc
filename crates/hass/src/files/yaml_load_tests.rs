#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use crate::files::yaml_set::MemSet;

fn set(files: &[(&str, &str)]) -> MemSet {
    files.iter().fold(MemSet::new(), |set, (path, text)| set.with(path, text.as_bytes()))
}

fn load(files: &[(&str, &str)]) -> Result<YamlRead, LoadError> {
    read(&set(files))
}

fn text(camera: &RawCamera, key: &str) -> Option<String> {
    camera.config.get(key).and_then(Value::as_str).map(str::to_owned)
}

const CAM: &str = "- platform: ffmpeg\n  name: Door\n  input: rtsp://10.0.0.5/door\n";

#[test]
fn no_configuration_file_is_no_camera() {
    let read = load(&[]).unwrap();
    assert!(read.cameras.is_empty());
    assert_eq!(read.watched, [(ROOT_FILE.to_owned(), None)]);
}

#[test]
fn a_list_of_platforms_written_in_the_root_is_read_in_order() {
    let read = load(&[(
        ROOT_FILE,
        "homeassistant:\n  name: Home\nlight:\n  - platform: x\ncamera:\n  - platform: FFmpeg\n    name: Door\n    input: rtsp://a/b\n  - platform: generic\n    name: Yard\n",
    )])
    .unwrap();
    let platforms: Vec<&str> = read.cameras.iter().map(|c| c.platform.as_str()).collect();
    assert_eq!(platforms, ["ffmpeg", "generic"]);
    assert_eq!(text(&read.cameras[0], "name").as_deref(), Some("Door"));
    assert!(read.cameras[0].config.get("platform").is_none());
    assert!(read.notes.is_empty());
}

#[test]
fn a_single_mapping_and_the_repeated_key_forms_are_read() {
    let read = load(&[(
        ROOT_FILE,
        "camera:\n  platform: generic\n  name: One\ncamera ffmpeg:\n  - platform: ffmpeg\n    name: Two\ncamera 3:\n  - platform: mjpeg\n    name: Three\n",
    )])
    .unwrap();
    let names: Vec<Option<String>> = read.cameras.iter().map(|c| text(c, "name")).collect();
    assert_eq!(names, [Some("One".into()), Some("Two".into()), Some("Three".into())]);
}

#[test]
fn an_entry_without_a_platform_is_not_a_camera() {
    let read = load(&[(ROOT_FILE, "camera:\n  - name: lonely\n  - platform: generic\n")]).unwrap();
    assert_eq!(read.cameras.len(), 1);
}

#[test]
fn include_reads_a_file_and_secret_reads_secrets_yaml() {
    let read = load(&[
        (ROOT_FILE, "camera: !include cameras.yaml\n"),
        ("cameras.yaml", "- platform: ffmpeg\n  name: Door\n  input: !secret door_url\n"),
        (SECRETS_FILE, "door_url: rtsp://user:pw@10.0.0.5/door\n"),
    ])
    .unwrap();
    assert_eq!(read.cameras.len(), 1);
    assert_eq!(text(&read.cameras[0], "input").as_deref(), Some("rtsp://user:pw@10.0.0.5/door"));
    assert!(read.notes.is_empty(), "{:?}", read.notes);
    let watched: Vec<&str> = read.watched.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(watched, [ROOT_FILE, "cameras.yaml", SECRETS_FILE]);
    assert!(read.watched.iter().all(|(_, stamp)| stamp.is_some()));
}

#[test]
fn a_secret_is_looked_for_beside_the_file_then_above_it() {
    let read = load(&[
        (ROOT_FILE, "camera: !include cams/all.yaml\n"),
        ("cams/all.yaml", "- platform: ffmpeg\n  name: A\n  input: !secret one\n- platform: ffmpeg\n  name: B\n  input: !secret two\n"),
        ("cams/secrets.yaml", "one: rtsp://near/one\n"),
        (SECRETS_FILE, "one: rtsp://far/one\ntwo: rtsp://far/two\n"),
    ])
    .unwrap();
    assert_eq!(text(&read.cameras[0], "input").as_deref(), Some("rtsp://near/one"));
    assert_eq!(text(&read.cameras[1], "input").as_deref(), Some("rtsp://far/two"));
}

#[test]
fn a_missing_secret_is_null_and_the_note_names_the_key_only() {
    let read = load(&[
        (ROOT_FILE, "camera:\n  - platform: ffmpeg\n    name: A\n    input: !secret nope\n"),
        (SECRETS_FILE, "other: hunter2\n"),
    ])
    .unwrap();
    assert_eq!(read.cameras[0].config.get("input"), Some(&Value::Null));
    assert_eq!(read.notes.len(), 1);
    assert!(read.notes[0].contains("nope") && !read.notes[0].contains("hunter2"), "{:?}", read.notes);
}

#[test]
fn a_secrets_file_that_does_not_parse_is_no_secrets_and_the_note_holds_none_of_it() {
    let read = load(&[
        (ROOT_FILE, "camera:\n  - platform: ffmpeg\n    name: A\n    input: !secret k\n"),
        (SECRETS_FILE, "k: hunter2\nbad: [unclosed\n"),
    ])
    .unwrap();
    assert_eq!(read.cameras.len(), 1);
    assert_eq!(read.cameras[0].config.get("input"), Some(&Value::Null));
    assert!(read.notes.iter().all(|n| !n.contains("hunter2")), "{:?}", read.notes);
}

#[test]
fn a_number_in_secrets_is_text() {
    let read = load(&[
        (ROOT_FILE, "camera:\n  - platform: generic\n    name: A\n    password: !secret pin\n"),
        (SECRETS_FILE, "pin: 1234\n"),
    ])
    .unwrap();
    assert_eq!(text(&read.cameras[0], "password").as_deref(), Some("1234"));
}

#[test]
fn the_four_directory_includes_read_what_home_assistant_reads() {
    let files = [
        ("cams/b.yaml", "- platform: ffmpeg\n  name: B\n- platform: ffmpeg\n  name: B2\n"),
        ("cams/a.yaml", "- platform: ffmpeg\n  name: A\n"),
        ("cams/.hidden.yaml", "- platform: ffmpeg\n  name: Hidden\n"),
        ("cams/readme.txt", "not yaml"),
        ("cams/secrets.yaml", "k: v\n"),
        ("cams/sub/c.yaml", "- platform: ffmpeg\n  name: C\n"),
        (".git/x.yaml", "- platform: ffmpeg\n  name: Git\n"),
    ];
    let names = |tag: &str| {
        let mut all = vec![(ROOT_FILE, format!("camera: !{tag} cams\n"))];
        all.extend(files.iter().map(|(p, t)| (*p, (*t).to_owned())));
        let owned: Vec<(&str, &str)> = all.iter().map(|(p, t)| (*p, t.as_str())).collect();
        let read = load(&owned).unwrap();
        read.cameras.iter().filter_map(|c| text(c, "name")).collect::<Vec<_>>()
    };
    assert_eq!(names("include_dir_merge_list"), ["A", "B", "B2", "C"]);
    // include_dir_list keeps each file as one item: a list inside a list is
    // still found, the same cameras come out.
    assert_eq!(names("include_dir_list"), ["A", "B", "B2", "C"]);
}

#[test]
fn include_dir_named_and_merge_named_build_mappings() {
    let read = load(&[
        (
            ROOT_FILE,
            "camera:\n  - platform: generic\n    name: x\nhomeassistant:\n  customize: !include_dir_named custom\n",
        ),
        ("custom/one.yaml", "platform: generic\nname: One\n"),
    ])
    .unwrap();
    // `homeassistant:` is not read: the directory is never opened.
    assert_eq!(read.cameras.len(), 1);
    assert!(read.watched.iter().all(|(p, _)| !p.starts_with("custom")), "{:?}", read.watched);

    let named = load(&[
        (ROOT_FILE, "camera ffmpeg: !include_dir_named cams\n"),
        ("cams/door.yaml", "platform: ffmpeg\nname: Door\ninput: rtsp://a/b\n"),
        ("cams/yard.yaml", "platform: ffmpeg\nname: Yard\ninput: rtsp://c/d\n"),
    ])
    .unwrap();
    // A mapping of file names to cameras: each value is one camera.
    assert!(named.cameras.is_empty(), "a camera is a list or a mapping that has a platform");

    let merged = load(&[
        (ROOT_FILE, "camera: !include_dir_merge_named cams\n"),
        ("cams/a.yaml", "platform: generic\nname: A\n"),
        ("cams/b.yaml", "platform: ffmpeg\nname: B\n"),
    ])
    .unwrap();
    // The files' keys are merged, the later file winning: one mapping, `platform: ffmpeg`.
    assert_eq!(merged.cameras.len(), 1);
    assert_eq!(merged.cameras[0].platform, "ffmpeg");
    assert_eq!(text(&merged.cameras[0], "name").as_deref(), Some("B"));
}

#[test]
fn packages_are_not_followed_and_the_other_keys_are_never_read() {
    let read = load(&[
        (
            ROOT_FILE,
            "homeassistant:\n  packages: !include_dir_named packages\nlight: !include lights.yaml\ncamera: !include cams.yaml\n",
        ),
        ("packages/p.yaml", "camera:\n  - platform: ffmpeg\n    name: InPackage\n"),
        ("lights.yaml", "- platform: x\n"),
        ("cams.yaml", CAM),
    ])
    .unwrap();
    assert_eq!(read.cameras.len(), 1);
    assert_eq!(text(&read.cameras[0], "name").as_deref(), Some("Door"));
    let watched: Vec<&str> = read.watched.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(watched, [ROOT_FILE, "cams.yaml"]);
}

#[test]
fn env_var_is_ignored_and_never_read() {
    // The variable exists in this process and must not come out.
    let read = load(&[(
        ROOT_FILE,
        "camera:\n  - platform: generic\n    name: A\n    stream_source: !env_var PATH\n  - platform: generic\n    name: B\n    password: !env_var PATH foo\n",
    )])
    .unwrap();
    assert_eq!(read.cameras.len(), 2);
    for camera in &read.cameras {
        assert!(camera.config.get("stream_source").is_none_or(Value::is_null));
        assert!(camera.config.get("password").is_none_or(Value::is_null));
    }
    assert!(read.notes.iter().any(|n| n.contains("env_var")), "{:?}", read.notes);
}

#[test]
fn any_other_tag_is_ignored_with_a_note() {
    let read =
        load(&[(ROOT_FILE, "camera:\n  - platform: generic\n    name: A\n    x: !input foo\n    y: !!binary AAAA\n")])
            .unwrap();
    assert_eq!(read.cameras.len(), 1);
    assert!(read.notes.iter().any(|n| n.contains("input")), "{:?}", read.notes);
}

#[test]
fn a_path_that_leaves_the_directory_is_refused_with_a_note() {
    for target in ["../outside.yaml", "/etc/passwd", "C:/Windows/win.ini", "a/../../b.yaml", "..\\x.yaml"] {
        let root = format!("camera: !include {target}\n");
        let read = load(&[(ROOT_FILE, &root), ("outside.yaml", CAM)]).unwrap();
        assert!(read.cameras.is_empty(), "{target}");
        assert!(
            read.notes.iter().any(|n| n.contains("leaves the configuration directory")),
            "{target}: {:?}",
            read.notes
        );
        assert_eq!(read.watched.len(), 1, "{target}: only the root is opened: {:?}", read.watched);
    }
}

#[test]
fn a_dotdot_that_stays_inside_is_followed() {
    let read = load(&[
        (ROOT_FILE, "camera: !include a/b.yaml\n"),
        ("a/b.yaml", "!include ../cams.yaml\n"),
        ("cams.yaml", CAM),
    ])
    .unwrap();
    assert_eq!(read.cameras.len(), 1);
}

#[test]
fn includes_nest_four_deep_and_no_more() {
    let chain = |links: usize| {
        let mut files = vec![(ROOT_FILE.to_owned(), "camera: !include f1.yaml\n".to_owned())];
        for n in 1..links {
            files.push((format!("f{n}.yaml"), format!("!include f{}.yaml\n", n + 1)));
        }
        files.push((format!("f{links}.yaml"), CAM.to_owned()));
        let owned: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
        load(&owned).unwrap()
    };
    assert_eq!(chain(MAX_INCLUDE_DEPTH).cameras.len(), 1, "four levels are read");
    let deeper = chain(MAX_INCLUDE_DEPTH + 2);
    assert!(deeper.cameras.is_empty());
    assert!(deeper.notes.iter().any(|n| n.contains("nest more than")), "{:?}", deeper.notes);
}

#[test]
fn a_file_that_includes_itself_stops_at_the_depth_bound() {
    let read = load(&[(ROOT_FILE, "camera: !include loop.yaml\n"), ("loop.yaml", "- !include loop.yaml\n")]).unwrap();
    assert!(read.cameras.is_empty());
    assert!(read.watched.len() <= MAX_INCLUDE_DEPTH + 2, "{:?}", read.watched);
}

#[test]
fn a_wide_fan_out_opens_no_more_than_the_file_limit() {
    let mut root = String::from("camera:\n");
    let mut files: Vec<(String, String)> = Vec::new();
    for n in 0..200 {
        root.push_str(&format!("  - !include c{n}.yaml\n"));
        files.push((format!("c{n}.yaml"), CAM.replace("Door", &format!("D{n}"))));
    }
    let mut all: Vec<(&str, &str)> = vec![(ROOT_FILE, root.as_str())];
    all.extend(files.iter().map(|(p, t)| (p.as_str(), t.as_str())));
    let read = load(&all).unwrap();
    let opened = read.watched.iter().filter(|(_, stamp)| stamp.is_some()).count();
    assert_eq!(opened, MAX_FILES);
    assert_eq!(read.cameras.len(), MAX_FILES - 1);
    assert!(read.notes.iter().any(|n| n.contains("files are already open")));
    assert!(read.notes.len() <= 33, "notes are bounded: {}", read.notes.len());
}

#[test]
fn a_file_of_a_directory_include_counts_too() {
    let mut files: Vec<(String, String)> = (0..100).map(|n| (format!("d/f{n:03}.yaml"), CAM.to_owned())).collect();
    files.push((ROOT_FILE.to_owned(), "camera: !include_dir_merge_list d\n".to_owned()));
    let all: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let read = load(&all).unwrap();
    assert!(read.cameras.len() < MAX_FILES, "{}", read.cameras.len());
    assert!(read.watched.iter().filter(|(_, s)| s.is_some()).count() <= MAX_FILES + 1);
}

#[test]
fn a_file_that_does_not_parse_is_an_error_naming_it_and_holding_none_of_it() {
    let error =
        load(&[(ROOT_FILE, "camera: !include cams.yaml\n"), ("cams.yaml", "pw: hunter2\n: [broken\n")]).unwrap_err();
    let LoadError::Parse { file, .. } = &error else { panic!("{error:?}") };
    assert_eq!(file, "cams.yaml");
    assert!(error.to_string().starts_with("cams.yaml: not valid YAML"), "{error}");
    assert!(!error.to_string().contains("hunter2") && !format!("{error:?}").contains("hunter2"));
    let root = load(&[(ROOT_FILE, "camera: [unclosed\n")]).unwrap_err();
    assert!(root.to_string().starts_with("configuration.yaml: not valid YAML"), "{root}");
}

#[test]
fn a_missing_include_is_a_note_and_the_rest_is_read() {
    let read =
        load(&[(ROOT_FILE, "camera:\n  - !include gone.yaml\n  - platform: generic\n    name: Kept\n")]).unwrap();
    assert_eq!(read.cameras.len(), 1);
    assert!(read.notes.iter().any(|n| n.contains("gone.yaml") && n.contains("not found")), "{:?}", read.notes);
    assert!(read.watched.contains(&("gone.yaml".to_owned(), None)));
}

#[test]
fn a_root_file_too_large_is_an_error() {
    let big = vec![b'#'; MAX_YAML_FILE_BYTES_FOR_TEST + 1];
    let set = MemSet::new().with(ROOT_FILE, &big);
    assert_eq!(read(&set).unwrap_err(), LoadError::Root(SetError::TooLarge));
}

const MAX_YAML_FILE_BYTES_FOR_TEST: usize = crate::files::MAX_YAML_FILE_BYTES;

#[test]
fn an_include_too_large_is_a_note() {
    let big = vec![b'#'; MAX_YAML_FILE_BYTES_FOR_TEST + 1];
    let set = MemSet::new()
        .with(ROOT_FILE, b"camera:\n  - !include big.yaml\n  - platform: generic\n    name: A\n")
        .with("big.yaml", &big);
    let read = read(&set).unwrap();
    assert_eq!(read.cameras.len(), 1);
    assert!(read.notes.iter().any(|n| n.contains("larger than")), "{:?}", read.notes);
}

#[test]
fn an_alias_bomb_is_refused_in_the_root_and_in_an_include_and_in_secrets() {
    let bomb = |prefix: &str| {
        let mut text = format!("{prefix}a0: &a0 [x, x, x, x, x, x, x, x, x]\n");
        for level in 1..10 {
            let refs = vec![format!("*a{}", level - 1); 9].join(", ");
            text.push_str(&format!("{prefix}a{level}: &a{level} [{refs}]\n"));
        }
        text
    };
    let started = std::time::Instant::now();
    // Under a key the root keeps (`camera <anything>`) it is built, and refused.
    let root = format!("camera:\n  - platform: generic\n    name: A\n{}", bomb("camera "));
    assert!(load(&[(ROOT_FILE, root.as_str())]).is_err());
    // Under any other key of the root it is skipped, never expanded.
    let skipped = format!("camera:\n  - platform: generic\n    name: A\n{}", bomb("other_"));
    assert_eq!(load(&[(ROOT_FILE, skipped.as_str())]).unwrap().cameras.len(), 1);
    let plain = bomb("");
    assert!(load(&[(ROOT_FILE, "camera: !include b.yaml\n"), ("b.yaml", plain.as_str())]).is_err());
    let read = load(&[
        (ROOT_FILE, "camera:\n  - platform: generic\n    name: A\n    password: !secret k\n"),
        (SECRETS_FILE, plain.as_str()),
    ])
    .unwrap();
    assert_eq!(read.cameras.len(), 1, "a secrets file nobody can read is no secrets");
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
}

#[test]
fn the_camera_count_is_bounded() {
    let mut root = String::from("camera:\n");
    for n in 0..MAX_YAML_CAMERAS + 50 {
        root.push_str(&format!("  - platform: ffmpeg\n    input: rtsp://h/{n}\n"));
    }
    let read = load(&[(ROOT_FILE, root.as_str())]).unwrap();
    assert_eq!(read.cameras.len(), MAX_YAML_CAMERAS);
    assert!(read.notes.iter().any(|n| n.contains("the rest is left out")), "{:?}", read.notes.last());
}

#[test]
fn a_camera_never_prints_its_values() {
    let read = load(&[(ROOT_FILE, "camera:\n  - platform: generic\n    name: A\n    password: hunter2\n")]).unwrap();
    let shown = format!("{read:?}");
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(shown.contains("generic"));
}

#[test]
fn the_watched_paths_carry_a_stamp_that_moves_with_the_file() {
    let first = read(&MemSet::new().with(ROOT_FILE, b"camera: []\n")).unwrap();
    let second = read(&MemSet::new().with(ROOT_FILE, b"camera: [] # more\n")).unwrap();
    assert_ne!(first.watched[0].1, second.watched[0].1);
}

#[test]
fn an_empty_or_comment_only_file_is_no_camera() {
    assert!(load(&[(ROOT_FILE, "")]).unwrap().cameras.is_empty());
    assert!(load(&[(ROOT_FILE, "# nothing\n")]).unwrap().cameras.is_empty());
    assert!(load(&[(ROOT_FILE, "- a\n- b\n")]).unwrap().cameras.is_empty());
}

#[test]
fn an_anchor_and_a_merge_key_are_resolved_like_home_assistant_does() {
    let read = load(&[(
        ROOT_FILE,
        "defaults: &d\n  platform: generic\n  username: admin\ncamera:\n  - <<: *d\n    name: One\n  - <<: *d\n    name: Two\n    username: other\n",
    )])
    .unwrap();
    assert_eq!(read.cameras.len(), 2);
    assert_eq!(text(&read.cameras[0], "username").as_deref(), Some("admin"));
    assert_eq!(text(&read.cameras[1], "username").as_deref(), Some("other"));
}

#[test]
fn a_failed_read_still_says_what_to_watch() {
    let set = set(&[(ROOT_FILE, "camera: !include cams.yaml\n"), ("cams.yaml", "x: [broken\n")]);
    let (outcome, watched) = read_watching(&set);
    assert!(matches!(outcome, Err(LoadError::Parse { .. })));
    let paths: Vec<&str> = watched.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, [ROOT_FILE, "cams.yaml"], "the file to fix is the one whose change is read for");
    assert!(watched.iter().all(|(_, stamp)| stamp.is_some()));
    let (good, watched_good) = read_watching(&set_good());
    assert_eq!(good.unwrap().watched, watched_good);
}

fn set_good() -> MemSet {
    set(&[(ROOT_FILE, "camera: !include cams.yaml\n"), ("cams.yaml", CAM)])
}
