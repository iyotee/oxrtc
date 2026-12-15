use super::*;

fn file_with(bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("token");
    std::fs::write(&path, bytes).unwrap();
    (dir, path)
}

#[test]
fn a_fixed_token_is_read_as_it_is() {
    let source = TokenSource::from(Secret::new("abc"));
    assert_eq!(source.read().unwrap().expose(), "abc");
}

#[test]
fn a_file_is_read_at_each_call_so_a_rotated_secret_is_followed() {
    let (_dir, path) = file_with(b"first\n");
    let source = TokenSource::file(&path);
    assert_eq!(source.read().unwrap().expose(), "first");
    std::fs::write(&path, b"  second \r\n").unwrap();
    assert_eq!(source.read().unwrap().expose(), "second");
}

#[test]
fn what_is_not_a_token_file_is_refused_without_naming_the_path_or_the_content() {
    let (dir, path) = file_with(b"");
    let cases: Vec<(PathBuf, &str)> = vec![
        (path.clone(), "holds no token"),
        // Windows will not open a directory at all; Unix opens it and says it is no plain file.
        (dir.path().to_path_buf(), "hass.token_file"),
        (dir.path().join("missing"), "cannot be read"),
    ];
    for (target, expected) in cases {
        let error = TokenSource::file(&target).read().unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains(&dir.path().display().to_string()), "{error}");
    }
    std::fs::write(&path, b"line one\nline two").unwrap();
    assert!(TokenSource::file(&path).read().unwrap_err().to_string().contains("holds no token"));
    std::fs::write(&path, [0xff, 0xfe, 0x41]).unwrap();
    assert!(TokenSource::file(&path).read().unwrap_err().to_string().contains("UTF-8"));
}

#[test]
fn a_file_over_the_cap_is_refused_and_one_at_the_cap_is_taken() {
    let (_dir, path) = file_with(&vec![b'a'; MAX_TOKEN_FILE_BYTES]);
    assert_eq!(TokenSource::file(&path).read().unwrap().expose().len(), MAX_TOKEN_FILE_BYTES);
    std::fs::write(&path, vec![b'a'; MAX_TOKEN_FILE_BYTES + 1]).unwrap();
    assert!(TokenSource::file(&path).read().unwrap_err().to_string().contains("larger than"));
}

#[test]
fn debug_and_id_never_show_the_token_or_the_path() {
    let fixed = TokenSource::from(Secret::new("super-secret-token"));
    let (_dir, path) = file_with(b"x");
    let file = TokenSource::file(&path);
    for source in [&fixed, &file] {
        let shown = format!("{source:?} {}", source.id());
        assert!(!shown.contains("super-secret-token"), "{shown}");
        assert!(!shown.contains(&path.display().to_string()), "{shown}");
    }
    assert_ne!(fixed.id(), file.id());
    assert_eq!(fixed.id(), TokenSource::from(Secret::new("super-secret-token")).id());
    assert_ne!(fixed.id(), TokenSource::from(Secret::new("another")).id());
}
