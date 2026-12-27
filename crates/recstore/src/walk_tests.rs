use std::time::{Duration, UNIX_EPOCH};

use super::*;
use crate::{Container, Platform};

/// A link to a directory: a symbolic link, or on Windows a junction, which
/// needs no privilege.
fn link_dir(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, target])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J");
    }
}

fn template(root: &Path, below: &str) -> PathTemplate {
    PathTemplate::parse(&format!("{}/{below}", root.display()), Container::Fmp4).unwrap()
}

fn record(template: &PathTemplate, stream: &str, second: u64) -> PathBuf {
    let start = UNIX_EPOCH + Duration::from_secs(1_796_000_000 + second);
    let path = template.encode(stream, start, &TimeZone::UTC).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"x").unwrap();
    path
}

fn streams(found: &[Found]) -> Vec<&str> {
    found.iter().map(|f| f.name.stream.as_str()).collect()
}

fn files(root: &Path, limits: WalkLimits) -> (usize, WalkStats) {
    let mut count = 0;
    let stats = walk(root, &[], limits, &mut |_| count += 1);
    (count, stats)
}

#[test]
fn the_segments_of_one_stream_or_of_all_oldest_first() {
    let dir = tempfile::tempdir().unwrap();
    let template = template(dir.path(), "%path/%Y-%m-%d_%H-%M-%S-%f_%z");
    let later = record(&template, "front", 60);
    record(&template, "back", 30);
    let first = record(&template, "front", 0);
    record(&template, "..", 90);
    std::fs::write(dir.path().join("front/notes.txt"), b"x").unwrap();

    let (found, stats) = template.segments(Some("front"), &TimeZone::UTC, WalkLimits::default()).unwrap();
    assert_eq!(found.iter().map(|f| &f.path).collect::<Vec<_>>(), [&first, &later]);
    assert_eq!(stats, WalkStats { entries: 3, ..WalkStats::default() });

    let (found, _) = template.segments(None, &TimeZone::UTC, WalkLimits::default()).unwrap();
    assert_eq!(streams(&found), ["front", "back", "front", ".."]);
    let (found, _) = template.segments(Some(".."), &TimeZone::UTC, WalkLimits::default()).unwrap();
    assert_eq!(streams(&found), [".."]);
}

#[test]
fn a_stream_in_the_file_name() {
    let dir = tempfile::tempdir().unwrap();
    let template = template(dir.path(), "%path_%s");
    record(&template, "front", 0);
    record(&template, "front_2", 1);
    let (found, _) = template.segments(Some("front"), &TimeZone::UTC, WalkLimits::default()).unwrap();
    assert_eq!(streams(&found), ["front"]);
}

#[test]
fn a_tree_that_is_not_there_holds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    for template in [template(&dir.path().join("none"), "%path/%s"), template(dir.path(), "%path/%s")] {
        for stream in [None, Some("cam")] {
            let (found, stats) = template.segments(stream, &TimeZone::UTC, WalkLimits::default()).unwrap();
            assert!(found.is_empty());
            assert_eq!(stats, WalkStats::default(), "{stream:?}");
        }
    }
}

#[test]
fn links_are_not_followed_out_of_the_root() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let elsewhere = template(outside.path(), "%path/%s");
    record(&elsewhere, "cam", 0);
    let template = template(dir.path(), "%path/%s");
    record(&template, "own", 1);
    // A stream's directory that is a link, and a link deeper in.
    link_dir(&outside.path().join("cam"), &dir.path().join("cam"));
    link_dir(outside.path(), &dir.path().join("own").join("more"));

    let (found, stats) = template.segments(None, &TimeZone::UTC, WalkLimits::default()).unwrap();
    assert_eq!(streams(&found), ["own"]);
    assert_eq!(stats.links, 2);
    let (found, stats) = template.segments(Some("cam"), &TimeZone::UTC, WalkLimits::default()).unwrap();
    assert!(found.is_empty());
    assert_eq!(stats.links, 1);
}

#[test]
fn a_root_that_is_a_link_is_the_operators() {
    let dir = tempfile::tempdir().unwrap();
    let disk = tempfile::tempdir().unwrap();
    let link = dir.path().join("recordings");
    link_dir(disk.path(), &link);
    let template = template(&link, "%path/%s");
    record(&template, "cam", 0);
    let (found, stats) = template.segments(Some("cam"), &TimeZone::UTC, WalkLimits::default()).unwrap();
    assert_eq!(streams(&found), ["cam"]);
    assert_eq!(stats.links, 0);
}

#[test]
fn the_walk_stops_at_its_bounds() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..10 {
        std::fs::write(dir.path().join(format!("f{n}")), b"x").unwrap();
    }
    let (count, stats) = files(dir.path(), WalkLimits { depth: 8, entries: 4 });
    assert_eq!((count, stats.entries, stats.full), (4, 4, true));
    let (count, stats) = files(dir.path(), WalkLimits { depth: 8, entries: 10 });
    assert_eq!((count, stats.full), (10, false));

    // A file at 8 parts is found, one at 9 is not.
    let deep = tempfile::tempdir().unwrap();
    let eighth = deep.path().join("1/2/3/4/5/6/7");
    std::fs::create_dir_all(eighth.join("8")).unwrap();
    std::fs::write(eighth.join("found"), b"x").unwrap();
    std::fs::write(eighth.join("8/missed"), b"x").unwrap();
    let (count, stats) = files(deep.path(), WalkLimits::default());
    assert_eq!((count, stats.too_deep), (1, 1));
}

/// Where the file system has no case, `Cam`'s directory is not `cam`'s: the
/// walk gives `cam` nothing of it, and the twin says why.
#[test]
fn a_directory_written_in_another_case_is_another_streams() {
    let dir = tempfile::tempdir().unwrap();
    let template = template(dir.path(), "%path/%s");
    record(&template, "Cam", 0);
    let folds = dir.path().join("cam").exists();
    assert_eq!(folds, Platform::HOST.folds_case(), "this temporary directory's file system");
    assert_eq!(case_twin(dir.path(), "cam").unwrap(), folds.then(|| "Cam".to_owned()));
    assert_eq!(case_twin(dir.path(), "Cam").unwrap(), None);
    assert_eq!(case_twin(dir.path(), "other").unwrap(), None);
    let (found, _) = template.segments(Some("cam"), &TimeZone::UTC, WalkLimits::default()).unwrap();
    assert!(found.is_empty(), "{found:?}");
}

/// Past Windows' 260 characters: made, written and found again.
#[test]
fn a_path_longer_than_260_characters() {
    let dir = tempfile::tempdir().unwrap();
    let long = "x".repeat(100);
    let template = template(dir.path(), &format!("{long}%path/{long}%path/{long}%s"));
    let name = "n".repeat(100);
    let path = record(&template, &name, 0);
    assert!(path.as_os_str().len() > 500, "{}", path.as_os_str().len());
    let (found, stats) = template.segments(Some(&name), &TimeZone::UTC, WalkLimits::default()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(stats.errors, 0);
    assert_eq!(std::fs::read(&found[0].path).unwrap(), b"x");
}
