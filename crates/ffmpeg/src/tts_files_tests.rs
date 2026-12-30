use super::*;

#[test]
fn a_file_is_private_named_by_the_module_and_removed_when_dropped() {
    let dir = PrivateDir::new(&std::env::temp_dir()).unwrap();
    let root = dir.path().to_owned();
    assert!(root.file_name().unwrap().to_string_lossy().starts_with("oxrtc-speech-"));
    let file = dir.write(b"Someone's here: 100% [now];", "txt").unwrap();
    assert_eq!(std::fs::read(file.path()).unwrap(), b"Someone's here: 100% [now];");
    let name = file.name().to_owned();
    assert!(name.starts_with('s') && name.ends_with(".txt"), "{name}");
    assert!(name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'), "{name}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&root).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(file.path()).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let path = file.path().to_owned();
    drop(file);
    assert!(!path.exists());
    drop(dir);
    assert!(!root.exists());
}

#[test]
fn an_extension_cannot_leave_the_directory() {
    let dir = PrivateDir::new(&std::env::temp_dir()).unwrap();
    let file = dir.write(b"x", "../../wav").unwrap();
    assert_eq!(file.path().parent(), Some(dir.path()));
    assert!(file.name().ends_with(".wav"), "{}", file.name());
    let other = dir.write(b"y", "wav").unwrap();
    assert_ne!(file.name(), other.name());
}

#[test]
fn two_directories_are_two_and_a_parent_that_is_missing_is_an_error() {
    let one = PrivateDir::new(&std::env::temp_dir()).unwrap();
    let two = PrivateDir::new(&std::env::temp_dir()).unwrap();
    assert_ne!(one.path(), two.path());
    assert!(PrivateDir::new(&one.path().join("missing").join("deeper")).is_err());
}
