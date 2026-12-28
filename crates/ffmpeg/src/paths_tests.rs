//! Tests of the file check: every refusal, and what is accepted reaches FFmpeg
//! as `file:` and a canonical path.

use std::fs;

use super::*;

fn media() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = plain(fs::canonicalize(dir.path()).unwrap());
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("a.mp4"), b"x").unwrap();
    fs::write(root.join("sub").join("b.mp4"), b"x").unwrap();
    fs::write(root.join("-c.mp4"), b"x").unwrap();
    (dir, root)
}

fn check(text: &str, root: &Path) -> Result<ReadFile, PathError> {
    check_file_as(text, &[root.to_owned()], false)
}

#[test]
fn what_is_not_a_path_is_refused_before_the_file_system_is_touched() {
    let root = PathBuf::from("/nowhere");
    let long = "a".repeat(MAX_PATH_BYTES + 1);
    let cases = [
        ("", PathError::Empty),
        ("   ", PathError::Empty),
        (long.as_str(), PathError::TooLong(MAX_PATH_BYTES + 1)),
        ("/media/a\n.mp4", PathError::Control),
        ("/media/a\0.mp4", PathError::Control),
        ("-i", PathError::Option),
        ("-f lavfi", PathError::Option),
        ("--help", PathError::Option),
    ];
    for (text, expected) in cases {
        for windows in [false, true] {
            assert_eq!(check_file_as(text, std::slice::from_ref(&root), windows).unwrap_err(), expected, "{text:?}");
        }
    }
}

#[test]
fn no_root_is_no_file_input_and_the_sentence_names_the_key() {
    let error = check_file_as("/media/a.mp4", &[], false).unwrap_err();
    assert_eq!(error, PathError::FilesOff);
    assert!(error.to_string().contains("ffmpeg.allow_files"), "{error}");
}

#[test]
fn a_file_under_a_root_is_handed_over_as_file_and_its_canonical_path() {
    let (_guard, root) = media();
    let file = check(root.join("a.mp4").to_str().unwrap(), &root).unwrap();
    assert_eq!(file.path(), root.join("a.mp4"));
    assert_eq!(file.argument(), format!("file:{}", root.join("a.mp4").display()));
    assert!(!file.argument().starts_with('-'));
    // `..` is removed before the comparison, not after.
    let dotted = format!("{}/sub/../a.mp4", root.display());
    assert_eq!(check(&dotted, &root).unwrap().path(), root.join("a.mp4"));
}

#[test]
fn a_relative_name_is_read_under_the_root_and_a_dash_name_is_written_in_full() {
    let (_guard, root) = media();
    assert_eq!(check("sub/b.mp4", &root).unwrap().path(), root.join("sub").join("b.mp4"));
    // Relative or not, text that starts with `-` is an option to a reader of the line.
    assert_eq!(check("-c.mp4", &root).unwrap_err(), PathError::Option);
    let full = check(root.join("-c.mp4").to_str().unwrap(), &root).unwrap();
    assert!(full.argument().starts_with("file:"), "{}", full.argument());
}

#[test]
fn a_path_outside_every_root_is_refused_in_every_spelling() {
    let (_guard, root) = media();
    let (_other_guard, other) = media();
    let outside = other.join("a.mp4");
    assert_eq!(check(outside.to_str().unwrap(), &root).unwrap_err(), PathError::Outside);
    // `..` out of the root, and a sibling whose name starts with the root's.
    assert_eq!(check("../a.mp4", &root).unwrap_err(), PathError::NotFound);
    let escape = format!("{}/sub/../../{}/a.mp4", root.display(), other.file_name().unwrap().to_string_lossy());
    assert_eq!(check(&escape, &root).unwrap_err(), PathError::Outside);
    let sibling = PathBuf::from(format!("{}-twin", root.display()));
    fs::create_dir_all(&sibling).unwrap();
    fs::write(sibling.join("a.mp4"), b"x").unwrap();
    let error = check(sibling.join("a.mp4").to_str().unwrap(), &root).unwrap_err();
    fs::remove_dir_all(&sibling).unwrap();
    assert_eq!(error, PathError::Outside);
}

#[test]
fn a_directory_and_a_missing_file_are_not_files() {
    let (_guard, root) = media();
    assert_eq!(check(root.join("sub").to_str().unwrap(), &root).unwrap_err(), PathError::NotAFile);
    assert_eq!(check("nope.mp4", &root).unwrap_err(), PathError::NotFound);
    // A root that is a file allows that file and nothing beside it.
    let single = root.join("a.mp4");
    assert!(check(single.to_str().unwrap(), &single).is_ok());
    assert_eq!(check(root.join("sub").join("b.mp4").to_str().unwrap(), &single).unwrap_err(), PathError::Outside);
}

/// A link made where the platform lets the test make one.
fn link(target: &Path, at: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, at).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, at).is_ok();
    made
}

#[test]
fn a_link_that_leaves_the_root_is_refused_and_one_that_stays_is_followed() {
    let (_guard, root) = media();
    let (_other_guard, other) = media();
    if !link(&other.join("a.mp4"), &root.join("out.mp4")) {
        eprintln!("NOTE: this account may not make a symbolic link; the link test is not run");
        return;
    }
    assert_eq!(check("out.mp4", &root).unwrap_err(), PathError::Outside);
    assert!(link(&root.join("a.mp4"), &root.join("in.mp4")));
    assert_eq!(check("in.mp4", &root).unwrap().path(), root.join("a.mp4"));
}

/// A relative name is the first root's only while that root really holds it: a
/// link in the first root that leaves every root does not hide the file of the second.
#[test]
fn a_link_out_in_the_first_root_does_not_hide_the_name_of_the_second() {
    let (_first_guard, first) = media();
    let (_second_guard, second) = media();
    let (_other_guard, other) = media();
    if !link(&other.join("a.mp4"), &first.join("x.mp4")) {
        eprintln!("NOTE: this account may not make a symbolic link; the link test is not run");
        return;
    }
    fs::write(second.join("x.mp4"), b"x").unwrap();
    let roots = [first.clone(), second.clone()];
    assert_eq!(check_file_as("x.mp4", &roots, false).unwrap().path(), second.join("x.mp4"));
    // With no second copy it is still outside, not "no such file".
    assert_eq!(check_file_as("x.mp4", &roots[..1], false).unwrap_err(), PathError::Outside);
}

#[test]
fn a_file_swapped_for_a_link_after_the_check_is_caught_before_the_run() {
    let (_guard, root) = media();
    let (_other_guard, other) = media();
    let checked = check("sub/b.mp4", &root).unwrap();
    let roots = [root.clone()];
    assert_eq!(checked.recheck(&roots), Ok(()));
    // Gone: no longer the file that was checked.
    fs::remove_file(root.join("sub").join("b.mp4")).unwrap();
    assert_eq!(checked.recheck(&roots), Err(PathError::Changed));
    // Back, as a link out of the root.
    if link(&other.join("a.mp4"), &root.join("sub").join("b.mp4")) {
        assert_eq!(checked.recheck(&roots), Err(PathError::Changed));
    }
}

#[test]
fn windows_forms_that_name_more_than_a_file_are_refused() {
    let cases = [
        (r"\\?\C:\media\a.mp4", "\\\\?\\"),
        (r"\\.\PhysicalDrive0", "\\\\?\\"),
        ("//?/C:/media/a.mp4", "\\\\?\\"),
        (r"\\server\share\a.mp4", "UNC"),
        ("//server/share/a.mp4", "UNC"),
        (r"C:\media\a.mp4:stream", "alternate"),
        (r"C:\media\a.mp4:stream:$DATA", "alternate"),
        (r"C:\media\a.mp4::$DATA", "alternate"),
        (r"C:media:x", "alternate"),
        (r"C:\media\CON", "reserved"),
        (r"C:\media\nul.mp4", "reserved"),
        (r"C:\media\Com1", "reserved"),
        (r"C:\media\LPT9.txt", "reserved"),
        (r"C:\media\CONIN$", "reserved"),
        (r"C:\media\a.mp4.", "dot or a space"),
        (r"C:\media\a.mp4 ", "dot or a space"),
        (r"C:\media \a.mp4", "dot or a space"),
        (r"C:\media\*.mp4", "wildcard"),
        (r"C:\media\a?.mp4", "wildcard"),
        (r"C:\media\a|b.mp4", "wildcard"),
    ];
    for (text, word) in cases {
        match check_text(text, true) {
            Err(PathError::Form(what)) => assert!(what.contains(word), "{text}: {what}"),
            other => panic!("{text}: {other:?}"),
        }
    }
    // Ordinary names, and the same texts on a platform where they are only odd names.
    for text in [
        r"C:\media\clip.mp4",
        "C:/media/sub/clip.mp4",
        r"media\clip.mp4",
        "clips/a~b.mp4",
        "console.mp4",
        "com10.mp4",
        // A short name is resolved to the long one and compared with the roots, not refused as text.
        r"C:\Users\RUNNER~1\AppData\Local\Temp\a.mp4",
        r"C:\MEDIA~1\CLIP~12.MP4",
    ] {
        assert_eq!(check_text(text, true), Ok(()), "{text}");
    }
    for (text, _) in cases {
        assert_eq!(check_text(text, false), Ok(()), "{text}");
    }
}

#[test]
fn reserved_names_are_told_apart_from_names_that_only_look_like_them() {
    for name in ["con", "CON", "Nul", "aux", "prn", "com1", "LPT3", "com\u{b9}", "con ", "CONOUT$"] {
        assert!(reserved(name), "{name}");
    }
    for name in ["console", "com", "com0x", "com10", "lpt", "nulls", "a"] {
        assert!(!reserved(name), "{name}");
    }
}

#[test]
fn a_windows_volume_compares_without_regard_to_case() {
    let (root, path) = (Path::new("C:/Media"), Path::new("c:/media/Clips/a.mp4"));
    assert!(contains(root, path, true));
    assert!(contains(root, root, true));
    assert!(!contains(Path::new("C:/Media"), Path::new("C:/Media2/a.mp4"), true));
    assert!(!contains(Path::new("C:/Media/Clips"), Path::new("C:/Media"), true));
    // Where case matters, it does.
    if cfg!(unix) {
        assert!(!contains(Path::new("/media"), Path::new("/Media/a.mp4"), false));
        assert!(contains(Path::new("/media"), Path::new("/media/a.mp4"), false));
    }
}

#[test]
fn the_prefix_of_a_verbatim_path_is_removed_and_nothing_else_is() {
    assert_eq!(plain(PathBuf::from(r"\\?\C:\a.mp4")), PathBuf::from(r"C:\a.mp4"));
    assert_eq!(plain(PathBuf::from(r"\\?\UNC\h\s\a.mp4")), PathBuf::from(r"\\h\s\a.mp4"));
    assert_eq!(plain(PathBuf::from(r"\\?\GLOBALROOT\a")), PathBuf::from(r"\\?\GLOBALROOT\a"));
    assert_eq!(plain(PathBuf::from("/media/a.mp4")), PathBuf::from("/media/a.mp4"));
}

/// The 8.3 name of `path` as `cmd` spells it (`%~s`), or `None` when the volume
/// makes none (the same text comes back).
#[cfg(windows)]
fn short_spelling(path: &Path) -> Option<String> {
    let script = format!("for %I in (\"{}\") do @echo %~sI", path.display());
    let output = std::process::Command::new("cmd").args(["/C", &script]).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (text.contains('~')).then_some(text)
}

/// A short name is no way round the roots: it is spelled out in full when the
/// path is resolved, so a file under a root is the one it names and a file
/// outside is outside (F16 FFIN3 review: refusing the text refused a CI runner's
/// own `C:\Users\RUNNER~1\...` temporary directory).
#[cfg(windows)]
#[test]
fn a_short_name_is_resolved_to_the_long_path_and_compared_with_the_roots() {
    // The one short name every Windows installation has, when its volume makes them.
    let programs = Path::new(r"C:\PROGRA~1");
    if programs.is_dir() {
        let root = [PathBuf::from(r"C:\Program Files")];
        let long = resolve_under_as(r"C:\PROGRA~1", &root, true).unwrap();
        assert_eq!(long, Path::new(r"C:\Program Files"));
        assert_eq!(resolve_under_as(r"C:\PROGRA~1", &[PathBuf::from(r"C:\Windows")], true), Err(PathError::Outside));
    }
    let (_dir, root) = media();
    let inside = root.join("a long clip name.mp4");
    fs::write(&inside, b"x").unwrap();
    let outer = tempfile::tempdir().unwrap();
    let outside = outer.path().join("another long name.mp4");
    fs::write(&outside, b"x").unwrap();
    let (Some(short_inside), Some(short_outside)) = (short_spelling(&inside), short_spelling(&outside)) else {
        eprintln!("NOTE: this volume makes no 8.3 names, the short spelling is not checked");
        return;
    };
    let read = check(&short_inside, &root).unwrap();
    assert_eq!(read.path(), plain(fs::canonicalize(&inside).unwrap()));
    assert!(!read.argument().contains('~'), "{}", read.argument());
    assert_eq!(check(&short_outside, &root), Err(PathError::Outside));
}
