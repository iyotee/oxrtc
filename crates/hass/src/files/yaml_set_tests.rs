#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use super::*;

#[test]
fn join_normalises_a_path_written_in_a_file() {
    assert_eq!(join("", "cameras.yaml").as_deref(), Some("cameras.yaml"));
    assert_eq!(join("a/b", "../c.yaml").as_deref(), Some("a/c.yaml"));
    assert_eq!(join("a", "./x//y.yaml").as_deref(), Some("a/x/y.yaml"));
    assert_eq!(join("a", "sub\\f.yaml").as_deref(), Some("a/sub/f.yaml"));
    assert_eq!(join("", " padded.yaml ").as_deref(), Some("padded.yaml"));
    assert_eq!(join("a", ".").as_deref(), Some("a"));
}

#[test]
fn join_refuses_every_way_out_of_the_root() {
    for (dir, target) in [
        ("", "../secret.yaml"),
        ("a", "../../x"),
        ("", "a/../../x"),
        ("", "/etc/passwd"),
        ("", "\\windows\\system32"),
        ("", "C:/Windows/win.ini"),
        ("", "C:\\x"),
        ("", "a\0b"),
        ("", ""),
        ("", "   "),
    ] {
        assert_eq!(join(dir, target), None, "{dir:?} + {target:?}");
    }
}

#[test]
fn parent_is_the_directory_of_a_normalised_path() {
    assert_eq!(parent("a/b/c.yaml"), "a/b");
    assert_eq!(parent("c.yaml"), "");
}

#[test]
fn a_memory_set_lists_its_files_and_its_directories() {
    let set =
        MemSet::new().with("configuration.yaml", b"a").with("cams/one.yaml", b"b").with("cams/deep/two.yaml", b"c");
    let (root, _) = set.list("").unwrap();
    let names: Vec<(&str, bool)> = root.iter().map(|e| (e.name.as_str(), e.is_dir)).collect();
    assert_eq!(names, [("cams", true), ("configuration.yaml", false)]);
    let (cams, _) = set.list("cams").unwrap();
    let names: Vec<(&str, bool)> = cams.iter().map(|e| (e.name.as_str(), e.is_dir)).collect();
    assert_eq!(names, [("deep", true), ("one.yaml", false)]);
    assert_eq!(set.list("nope").unwrap_err(), SetError::NotFound);
    assert_eq!(set.read("nope.yaml").unwrap_err(), SetError::NotFound);
    assert_eq!(set.read("cams/one.yaml").unwrap().0, b"b");
}

#[test]
fn a_memory_set_refuses_a_file_over_the_limit() {
    let big = vec![b'x'; MAX_YAML_FILE_BYTES + 1];
    let set = MemSet::new().with("big.yaml", &big).with("ok.yaml", &big[..MAX_YAML_FILE_BYTES]);
    assert_eq!(set.read("big.yaml").unwrap_err(), SetError::TooLarge);
    assert_eq!(set.read("ok.yaml").unwrap().0.len(), MAX_YAML_FILE_BYTES);
}

fn disk() -> (tempfile::TempDir, DiskSet) {
    let dir = tempfile::tempdir().unwrap();
    let set = DiskSet::new(dir.path()).unwrap();
    (dir, set)
}

#[test]
fn a_disk_set_reads_a_file_and_stamps_it() {
    let (dir, set) = disk();
    std::fs::create_dir(dir.path().join("cams")).unwrap();
    std::fs::write(dir.path().join("cams").join("a.yaml"), b"- x: 1\n").unwrap();
    let (bytes, stamp) = set.read("cams/a.yaml").unwrap();
    assert_eq!(bytes, b"- x: 1\n");
    assert_eq!(stamp.0, 7);
    assert_eq!(set.stamp("cams/a.yaml"), Some(stamp));
    assert_eq!(set.stamp("cams/missing.yaml"), None);
    assert_eq!(set.read("cams/missing.yaml").unwrap_err(), SetError::NotFound);
}

#[test]
fn a_disk_set_refuses_a_file_over_the_limit_without_reading_it_all() {
    let (dir, set) = disk();
    let file = std::fs::File::create(dir.path().join("big.yaml")).unwrap();
    file.set_len(MAX_YAML_FILE_BYTES as u64 + 1).unwrap();
    assert_eq!(set.read("big.yaml").unwrap_err(), SetError::TooLarge);
    file.set_len(MAX_YAML_FILE_BYTES as u64).unwrap();
    assert_eq!(set.read("big.yaml").unwrap().0.len(), MAX_YAML_FILE_BYTES);
}

#[test]
fn a_directory_is_not_a_file_and_a_file_is_not_a_directory() {
    let (dir, set) = disk();
    std::fs::create_dir(dir.path().join("d")).unwrap();
    std::fs::write(dir.path().join("f.yaml"), b"x").unwrap();
    assert_eq!(set.read("d").unwrap_err(), SetError::NotRegular);
    assert_eq!(set.list("f.yaml").unwrap_err(), SetError::NotRegular);
}

#[test]
fn a_disk_listing_is_sorted_and_marks_directories() {
    let (dir, set) = disk();
    std::fs::create_dir(dir.path().join("b")).unwrap();
    std::fs::write(dir.path().join("z.yaml"), b"").unwrap();
    std::fs::write(dir.path().join("a.yaml"), b"").unwrap();
    let (entries, _) = set.list("").unwrap();
    let names: Vec<(&str, bool)> = entries.iter().map(|e| (e.name.as_str(), e.is_dir)).collect();
    assert_eq!(names, [("a.yaml", false), ("b", true), ("z.yaml", false)]);
}

#[test]
fn a_listing_is_bounded() {
    let (dir, set) = disk();
    for n in 0..MAX_DIR_ENTRIES + 20 {
        std::fs::write(dir.path().join(format!("f{n:05}.yaml")), b"").unwrap();
    }
    assert_eq!(set.list("").unwrap().0.len(), MAX_DIR_ENTRIES);
}

#[test]
fn a_root_that_does_not_exist_is_no_set() {
    let (dir, _) = disk();
    assert!(DiskSet::new(&dir.path().join("nope")).is_none());
}

/// A symlink needs a privilege on Windows; the test runs where it can be made
/// (the Unix jobs of the CI), and says so where it cannot.
fn symlink_dir(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, link).is_ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        false
    }
}

fn symlink_file(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        false
    }
}

#[test]
fn a_symlink_to_a_file_outside_the_root_is_refused_and_one_inside_is_followed() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret.yaml"), b"token: nope\n").unwrap();
    let (dir, set) = disk();
    std::fs::write(dir.path().join("real.yaml"), b"a: 1\n").unwrap();
    let out_made = symlink_file(&outside.path().join("secret.yaml"), &dir.path().join("out.yaml"));
    let in_made = symlink_file(&dir.path().join("real.yaml"), &dir.path().join("in.yaml"));
    if !out_made || !in_made {
        eprintln!("no symlink can be made here: the case is covered by the Unix jobs");
        return;
    }
    assert_eq!(set.read("out.yaml").unwrap_err(), SetError::Outside);
    assert_eq!(set.read("in.yaml").unwrap().0, b"a: 1\n");
}

#[test]
fn a_symlink_to_a_directory_outside_is_neither_listed_nor_entered() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("x.yaml"), b"a: 1\n").unwrap();
    let (dir, set) = disk();
    std::fs::write(dir.path().join("ok.yaml"), b"").unwrap();
    if !symlink_dir(outside.path(), &dir.path().join("away")) {
        eprintln!("no symlink can be made here: the case is covered by the Unix jobs");
        return;
    }
    assert_eq!(set.list("away").unwrap_err(), SetError::Outside);
    assert_eq!(set.read("away/x.yaml").unwrap_err(), SetError::Outside);
    let names: Vec<String> = set.list("").unwrap().0.into_iter().map(|e| e.name).collect();
    assert_eq!(names, ["ok.yaml"]);
}

/// The first half of the stamp, without the time: two readings within one tick of the clock have the same.
#[test]
fn a_directorys_stamp_tells_a_name_that_came_or_went_without_the_time() {
    let (dir, set) = disk();
    let folder = dir.path().join("cams");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("one.yaml"), b"a: 1\n").unwrap();
    let names = || set.stamp("cams").unwrap().0;
    let one = names();
    assert_eq!(set.list("cams").unwrap().1.0, one, "a listing and a look give the same stamp");
    std::fs::write(folder.join("two.yaml"), b"b: 1\n").unwrap();
    let two = names();
    assert_ne!(two, one, "a file came");
    std::fs::rename(folder.join("two.yaml"), folder.join("three.yaml")).unwrap();
    assert_ne!(names(), two, "a file changed its name");
    std::fs::remove_file(folder.join("three.yaml")).unwrap();
    assert_eq!(names(), one, "as it was at first");
}

#[test]
fn the_errors_say_nothing_of_any_file() {
    for error in [SetError::NotFound, SetError::Outside, SetError::TooLarge, SetError::NotRegular, SetError::Io] {
        let text = error.to_string();
        assert!(!text.contains('/') && !text.contains('\\'), "{text}");
    }
}
