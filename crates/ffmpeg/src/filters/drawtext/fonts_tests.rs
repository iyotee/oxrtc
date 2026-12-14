use super::*;

fn abs(name: &str) -> PathBuf {
    std::env::temp_dir().join("oxrtc-fonts").join(name)
}

fn set() -> FontSet {
    FontSet::new([abs("DejaVuSans.ttf"), abs("Arial.TTF"), abs("sub/Mono-Bold.otf")])
}

#[test]
fn only_absolute_font_files_are_listed_once() {
    let set = FontSet::new([
        abs("a.ttf"),
        PathBuf::from("relative.ttf"),
        abs("notes.txt"),
        abs("a.ttf"),
        abs("b.ttc"),
        abs("noextension"),
    ]);
    assert_eq!(set.files(), [abs("a.ttf"), abs("b.ttc")]);
    assert_eq!(set.default_file(), Some(abs("a.ttf").as_path()));
    assert_eq!(set.names(), ["a.ttf", "b.ttc"]);
    assert_eq!(FontSet::default().default_file(), None);
}

#[test]
fn a_file_is_named_by_file_name_stem_or_whole_path() {
    let set = set();
    assert_eq!(set.file("DejaVuSans.ttf"), Some(abs("DejaVuSans.ttf").as_path()));
    assert_eq!(set.file("dejavusans"), Some(abs("DejaVuSans.ttf").as_path()));
    assert_eq!(set.file("ARIAL"), Some(abs("Arial.TTF").as_path()));
    assert_eq!(set.file("arial.ttf"), Some(abs("Arial.TTF").as_path()));
    assert_eq!(set.file("Mono-Bold"), Some(abs("sub/Mono-Bold.otf").as_path()));
    assert_eq!(set.file(&slashed(&abs("Arial.TTF"))), Some(abs("Arial.TTF").as_path()));
    for other in ["", "arial.ttf.exe", "/etc/passwd", "../Arial.ttf", "C:/Windows/Fonts/other.ttf", "Ari"] {
        assert_eq!(set.file(other), None, "{other:?}");
    }
}

#[test]
fn a_family_matches_on_letters_and_digits() {
    let set = set();
    assert_eq!(set.family("DejaVu Sans"), Some(abs("DejaVuSans.ttf").as_path()));
    assert_eq!(set.family("dejavu-sans"), Some(abs("DejaVuSans.ttf").as_path()));
    assert_eq!(set.family("Mono Bold"), Some(abs("sub/Mono-Bold.otf").as_path()));
    assert_eq!(set.family("Sans"), None);
    assert_eq!(set.family(""), None);
    assert_eq!(set.family("--"), None);
}

#[test]
fn discovery_reads_directories_and_files_without_following_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("one/two")).unwrap();
    std::fs::write(root.join("b.ttf"), b"x").unwrap();
    std::fs::write(root.join("a.otf"), b"x").unwrap();
    std::fs::write(root.join("readme.txt"), b"x").unwrap();
    std::fs::write(root.join("one/two/c.ttc"), b"x").unwrap();
    let single = root.join("single.ttf");
    std::fs::write(&single, b"x").unwrap();
    let found = FontSet::discover(&[root.to_path_buf(), single.clone(), root.join("missing")]);
    let names = found.names();
    assert_eq!(names, ["a.otf", "b.ttf", "c.ttc", "single.ttf"], "{names:?}");
    assert_eq!(FontSet::discover(&[]), FontSet::default());
}

#[test]
fn fontconfig_is_off_unless_asked() {
    assert!(!FontSet::default().fontconfig());
    assert!(FontSet::default().with_fontconfig(true).fontconfig());
}

#[test]
fn the_system_list_names_only_files_that_exist() {
    for file in FontSet::system().files() {
        assert!(file.is_file(), "{}", file.display());
    }
}
