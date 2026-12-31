#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// A temporary tree, removed with the guard.
struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "oxrtc-files-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, relative: &str, bytes: usize) -> PathBuf {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, vec![0_u8; bytes]).unwrap();
        path
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn names(files: &[MediaFile]) -> Vec<&str> {
    files.iter().map(|f| f.name.as_str()).collect()
}

#[test]
fn only_media_files_are_listed_by_name_with_a_size_and_a_source() {
    let tree = Tree::new();
    tree.file("clip.mp4", 12_897_485);
    tree.file("Song.MP3", 2048);
    tree.file("notes.txt", 10);
    tree.file("movie", 10);
    tree.file("sub/a.mkv", 100);
    let files = list(std::slice::from_ref(&tree.0));
    assert_eq!(names(&files), ["clip.mp4", "Song.MP3", "sub/a.mkv"], "sorted without regard to case, no other file");
    assert!(files[0].info.starts_with("12.3 MiB, "), "{}", files[0].info);
    assert!(files[1].info.starts_with("2.0 KiB, "), "{}", files[1].info);
    let url = &files[0].url;
    assert!(url.starts_with("ffmpeg:") && url.ends_with("/clip.mp4") && !url.contains('\\'), "{url}");
    assert!(!url.contains("//?/"), "no Windows verbatim prefix: {url}");
}

#[test]
fn the_walk_goes_three_directories_down() {
    let tree = Tree::new();
    tree.file("a/b/c/deep.mp4", 1);
    tree.file("a/b/c/d/deeper.mp4", 1);
    assert_eq!(names(&list(std::slice::from_ref(&tree.0))), ["a/b/c/deep.mp4"]);
}

#[test]
fn more_files_than_the_bound_are_cut() {
    let tree = Tree::new();
    for n in 0..1100 {
        tree.file(&format!("f{n:04}.mp4"), 1);
    }
    tree.file("other/g.mp4", 1);
    let files = list(std::slice::from_ref(&tree.0));
    assert_eq!(files.len(), 1101.min(MAX_ENTRIES));
}

#[test]
fn a_name_that_cannot_be_a_source_is_not_listed() {
    let tree = Tree::new();
    tree.file("good.mp4", 1);
    tree.file("tag#1.mp4", 1);
    tree.file("dir#2/inside.mp4", 1);
    assert_eq!(names(&list(std::slice::from_ref(&tree.0))), ["good.mp4"]);
}

#[cfg(unix)]
#[test]
fn a_control_character_in_a_name_is_not_listed() {
    let tree = Tree::new();
    tree.file("good.mp4", 1);
    tree.file("bad\nname.mp4", 1);
    tree.file("esc\u{1b}[31m.mp4", 1);
    assert_eq!(names(&list(std::slice::from_ref(&tree.0))), ["good.mp4"]);
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_root_is_not_followed_and_one_inside_is() {
    let tree = Tree::new();
    let outside = Tree::new();
    outside.file("secret.mp4", 1);
    outside.file("dir/secret2.mp4", 1);
    tree.file("real.mp4", 1);
    std::os::unix::fs::symlink(outside.0.join("secret.mp4"), tree.0.join("out.mp4")).unwrap();
    std::os::unix::fs::symlink(&outside.0, tree.0.join("outdir")).unwrap();
    std::os::unix::fs::symlink(tree.0.join("real.mp4"), tree.0.join("in.mp4")).unwrap();
    assert_eq!(names(&list(std::slice::from_ref(&tree.0))), ["in.mp4", "real.mp4"]);
}

#[cfg(unix)]
#[test]
fn an_unreadable_directory_is_skipped() {
    use std::os::unix::fs::PermissionsExt;
    let tree = Tree::new();
    tree.file("ok.mp4", 1);
    tree.file("locked/x.mp4", 1);
    let locked = tree.0.join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let files = list(std::slice::from_ref(&tree.0));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    // Running as root reads it anyway.
    assert!(names(&files) == ["ok.mp4"] || names(&files) == ["locked/x.mp4", "ok.mp4"], "{:?}", names(&files));
}

#[test]
fn a_missing_root_lists_nothing_and_a_file_root_lists_itself() {
    let tree = Tree::new();
    let clip = tree.file("one.mp4", 1);
    tree.file("two.mp4", 1);
    assert!(list(&[tree.0.join("missing")]).is_empty());
    assert!(list(&[]).is_empty());
    assert_eq!(names(&list(&[clip, tree.0.join("missing")])), ["one.mp4"]);
}

#[test]
fn the_dates_are_the_gregorian_ones() {
    let at = |s: u64| date(UNIX_EPOCH + Duration::from_secs(s));
    assert_eq!(at(0), "1970-01-01 00:00");
    assert_eq!(at(951_782_400), "2000-02-29 00:00");
    assert_eq!(at(1_709_164_800 + 3600 * 23 + 59 * 60 + 59), "2024-02-29 23:59");
    assert_eq!(at(1_700_000_000), "2023-11-14 22:13");
    assert_eq!(at(4_102_444_800), "2100-01-01 00:00");
}

#[test]
fn the_sizes_are_in_binary_units() {
    assert_eq!(size(0), "0 B");
    assert_eq!(size(1023), "1023 B");
    assert_eq!(size(1024), "1.0 KiB");
    assert_eq!(size(12_897_485), "12.3 MiB");
    assert_eq!(size(1_610_612_736), "1.5 GiB");
    assert_eq!(size(5 * 1024 * 1024 * 1024 * 1024), "5120.0 GiB");
}

#[test]
fn a_windows_verbatim_path_is_shown_plainly() {
    assert_eq!(plain(Path::new(r"\\?\C:\media\clip.mp4")), "C:/media/clip.mp4");
    assert_eq!(plain(Path::new(r"\\?\UNC\srv\share\clip.mp4")), "//srv/share/clip.mp4");
    assert_eq!(plain(Path::new("/media/clip.mp4")), "/media/clip.mp4");
}

/// A junction needs no privilege, so it is what a Windows machine has where a
/// Unix one has a symbolic link: one that leaves the root is not listed.
#[cfg(windows)]
#[test]
fn a_junction_out_of_the_root_is_not_followed() {
    let (tree, outside) = (Tree::new(), Tree::new());
    tree.file("real.mp4", 1);
    outside.file("secret.mp4", 1);
    let link = tree.0.join("away");
    let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&outside.0).output();
    assert!(made.unwrap().status.success(), "mklink /J");
    assert!(link.join("secret.mp4").is_file(), "the junction works");
    assert_eq!(names(&list(std::slice::from_ref(&tree.0))), ["real.mp4"]);
    std::fs::remove_dir(&link).unwrap();
}
