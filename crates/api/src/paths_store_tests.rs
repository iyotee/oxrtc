use super::*;
use crate::config::PathValue;

fn section(names: &[&str]) -> PathsSection {
    let mut s = PathsSection::default();
    for name in names {
        s.entries.push(((*name).to_owned(), PathPartial::default()));
    }
    s
}

fn run(s: &PathsSection, change: Change<'_>) -> Result<PathsSection, PathsFailure> {
    apply(s, change)
}

fn names(s: &PathsSection) -> Vec<&str> {
    s.entries.iter().map(|(n, _)| n.as_str()).collect()
}

fn max_readers(s: &PathsSection, name: &str) -> Option<i64> {
    s.entries.iter().find(|(n, _)| n == name)?.1.get("maxReaders")?.as_int()
}

#[test]
fn add_patch_replace_and_remove_follow_mediamtx() {
    let s = section(&["cam1"]);
    let s = run(&s, Change::Add("new1", br#"{"maxReaders": 2}"#)).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(names(&s), ["cam1", "new1"]);
    assert_eq!(max_readers(&s, "new1"), Some(2));
    // A second add is 400, with MediaMTX's words.
    let twice = run(&s, Change::Add("new1", b"{}")).unwrap_err();
    assert_eq!((twice.status, twice.message.as_str()), (400, "path already exists"));
    // A patch merges: the other keys stay.
    let s = run(&s, Change::Patch("new1", br#"{"sourceOnDemand": true, "source": "rtsp://127.0.0.1:9/x"}"#))
        .unwrap_or_else(|e| panic!("{e:?}"));
    let s = run(&s, Change::Patch("new1", br#"{"maxReaders": 5}"#)).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(max_readers(&s, "new1"), Some(5));
    assert!(s.entries.get(1).is_some_and(|(_, e)| e.get("source").is_some()), "the patch kept the source");
    // A patch of a path that is not there is 404.
    let missing = run(&s, Change::Patch("zzz", b"{}")).unwrap_err();
    assert_eq!((missing.status, missing.message.as_str()), (404, "path not found"));
    // A replace gives defaults for the rest, and creates a path that is not there.
    let s = run(&s, Change::Replace("new1", br#"{"maxReaders": 1}"#)).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(s.entries.get(1).is_some_and(|(_, e)| e.get("source").is_none() && e.len() == 1));
    let s = run(&s, Change::Replace("zzz", br#"{"maxReaders": 1}"#)).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(names(&s), ["cam1", "new1", "zzz"]);
    // A delete, and a second delete is 404.
    let s = run(&s, Change::Remove("new1")).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(names(&s), ["cam1", "zzz"]);
    assert_eq!(run(&s, Change::Remove("new1")).unwrap_err().status, 404);
}

#[test]
fn a_change_that_fails_changes_nothing() {
    let s = section(&["cam1"]);
    // The refusals of the file apply to what the API adds (M2).
    let error = run(&s, Change::Add("~^dyn(.+)$", br#"{"source": "rtsp://127.0.0.1:9/x"}"#)).unwrap_err();
    assert_eq!(error.status, 400);
    assert!(error.message.contains("sourceOnDemand"), "{error:?}");
    for (name, body) in [
        ("bad~name", "{}"),
        ("a b", "{}"),
        ("/lead", "{}"),
        ("x", r#"{"nosuch": 1}"#),
        ("x", r#"{"maxReaders": "1"}"#),
        ("~(", "{}"),
    ] {
        assert_eq!(run(&s, Change::Add(name, body.as_bytes())).unwrap_err().status, 400, "{name} {body}");
    }
    let invalid = run(&s, Change::Add("a b", b"{}")).unwrap_err();
    assert!(invalid.message.starts_with("invalid path name 'a b': "), "{invalid:?}");
}

#[test]
fn the_names_all_and_all_others_are_one_entry() {
    let s = section(&["all"]);
    assert_eq!(run(&s, Change::Add("all_others", b"{}")).unwrap_err().message, "path already exists");
    assert_eq!(run(&s, Change::Add("~^.*$", b"{}")).unwrap_err().message, "path already exists");
    let s = run(&s, Change::Patch("all_others", br#"{"maxReaders": 3}"#)).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(max_readers(&s, "all"), Some(3));
    let s = run(&s, Change::Remove("~^.*$")).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(s.entries.is_empty());
    let s = run(&s, Change::Add("all", b"{}")).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(names(&s), ["all_others"]);
}

#[test]
fn the_defaults_are_patched_and_apply_to_the_next_entry() {
    let s = section(&["cam1"]);
    let s = run(&s, Change::PatchDefaults(br#"{"maxReaders": 7}"#)).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(s.defaults.get("maxReaders").and_then(PathValue::as_int), Some(7));
    let s = run(&s, Change::Add("n3", b"{}")).unwrap_or_else(|e| panic!("{e:?}"));
    let defaults = &s.defaults;
    let entry = s.entries.iter().find(|(n, _)| n == "n3").map(|(_, e)| e).unwrap_or_else(|| panic!("n3"));
    assert_eq!(crate::config::path_effective(defaults, entry, "maxReaders").as_int(), Some(7));
    assert_eq!(run(&s, Change::PatchDefaults(br#"{"nosuch": 1}"#)).unwrap_err().status, 400);
}

#[test]
fn a_defaults_change_that_breaks_an_entry_is_refused() {
    let s = run(&section(&[]), Change::Add("cam", br#"{"source": "rtsp://127.0.0.1:9/x"}"#))
        .unwrap_or_else(|e| panic!("{e:?}"));
    // `sourceOnDemand` with a source of `publisher` is useless: the entry has a source, so this holds.
    assert!(run(&s, Change::PatchDefaults(br#"{"sourceOnDemand": true}"#)).is_ok());
    let s = run(&s, Change::Add("pub", b"{}")).unwrap_or_else(|e| panic!("{e:?}"));
    let error = run(&s, Change::PatchDefaults(br#"{"sourceOnDemand": true}"#)).unwrap_err();
    assert_eq!(error.status, 400, "{error:?}");
}

#[test]
fn a_patch_keeps_a_secret_sent_back_as_shown() {
    let s = run(&section(&[]), Change::Add("cam", br#"{"source": "rtsp://admin:hunter2@127.0.0.1:9/x"}"#))
        .unwrap_or_else(|e| panic!("{e:?}"));
    let shown =
        crate::paths_conf_json::conf_json("cam", &s.defaults, s.entries.first().map(|(_, e)| e).unwrap_or(&s.defaults));
    let echo = shown.to_string();
    assert!(!echo.contains("hunter2"));
    let patched = run(&s, Change::Patch("cam", echo.as_bytes())).unwrap_or_else(|e| panic!("{e:?}"));
    let entry = |section: &PathsSection| section.entries.first().map(|(_, e)| e.clone()).unwrap_or_default();
    assert_eq!(entry(&patched).get("source"), entry(&s).get("source"), "the secret is the old one");
    let effective =
        |section: &PathsSection| crate::paths_conf_json::conf_json("cam", &section.defaults, &entry(section));
    assert_eq!(effective(&patched), effective(&s), "the shown object, sent back, changes no value in force");
}

#[test]
fn the_table_is_bounded() {
    let mut s = PathsSection::default();
    for i in 0..MAX_PATH_ENTRIES {
        s.entries.push((format!("p{i}"), PathPartial::default()));
    }
    let error = run(&s, Change::Add("one-more", b"{}")).unwrap_err();
    assert_eq!(error.status, 400);
    let long = "a".repeat(MAX_PATH_NAME_BYTES + 1);
    assert_eq!(run(&section(&[]), Change::Add(&long, b"{}")).unwrap_err().status, 400);
}

#[test]
fn memory_paths_updates_under_one_lock_and_keeps_the_table_when_refused() {
    let table = MemoryPaths::new(section(&["cam1"]));
    table.update(&mut |s| apply(s, Change::Add("a", b"{}"))).unwrap_or_else(|e| panic!("{e:?}"));
    let refused = table.update(&mut |s| apply(s, Change::Add("a", b"{}")));
    assert_eq!(refused.unwrap_err().message, "path already exists");
    assert_eq!(names(&table.current()), ["cam1", "a"]);
}
