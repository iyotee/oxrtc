use std::io::Read;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

fn directory(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!("oxrtc-filesink-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn write(sink: &mut FileSink, lines: &[&str]) {
    for line in lines {
        sink.write_line(format!("{line}\n").as_bytes()).unwrap();
    }
}

#[test]
fn lines_append_to_the_file_of_an_earlier_run() {
    let path = directory("append").join("oxrtc.log");
    std::fs::write(&path, "old\n").unwrap();
    let mut sink = FileSink::open(&path, 0, 7).unwrap();
    write(&mut sink, &["new"]);
    assert_eq!(read(&path), "old\nnew\n");
}

#[test]
fn a_limit_of_zero_never_rotates() {
    let dir = directory("never");
    let path = dir.join("oxrtc.log");
    let mut sink = FileSink::open(&path, 0, 7).unwrap();
    for _ in 0..200 {
        write(&mut sink, &["a line that is long enough to matter, repeated"]);
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn rotation_renames_up_keeps_keep_files_and_removes_the_oldest() {
    let dir = directory("rotate");
    let path = dir.join("oxrtc.log");
    // 10 bytes a file: two 5-byte lines.
    let mut sink = FileSink::open(&path, 10, 2).unwrap();
    write(&mut sink, &["aaaa", "bbbb", "cccc", "dddd", "eeee", "ffff", "gggg"]);
    assert_eq!(read(&path), "gggg\n");
    assert_eq!(read(&rotation::name(&path, 1)), "eeee\nffff\n");
    assert_eq!(read(&rotation::name(&path, 2)), "cccc\ndddd\n");
    assert!(!rotation::name(&path, 3).exists(), "the oldest is removed");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
}

#[test]
fn nothing_kept_starts_the_file_over() {
    let dir = directory("keep0");
    let path = dir.join("oxrtc.log");
    let mut sink = FileSink::open(&path, 10, 0).unwrap();
    write(&mut sink, &["aaaa", "bbbb", "cccc"]);
    assert_eq!(read(&path), "cccc\n");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn a_line_longer_than_the_limit_is_kept_whole_in_a_file_of_its_own() {
    let path = directory("long").join("oxrtc.log");
    let mut sink = FileSink::open(&path, 4, 3).unwrap();
    write(&mut sink, &["x", "a very long line", "y"]);
    assert_eq!(read(&rotation::name(&path, 1)), "a very long line\n");
    assert_eq!(read(&path), "y\n");
}

#[test]
fn a_reader_holding_the_file_open_does_not_stop_a_rotation() {
    let path = directory("reader").join("oxrtc.log");
    let mut sink = FileSink::open(&path, 10, 2).unwrap();
    write(&mut sink, &["aaaa", "bbbb"]);
    // A log shipper tailing the file (on Windows: opened as std opens, with share-delete).
    let mut reader = File::open(&path).unwrap();
    write(&mut sink, &["cccc"]);
    let mut seen = String::new();
    reader.read_to_string(&mut seen).unwrap();
    assert_eq!(seen, "aaaa\nbbbb\n", "the reader goes on holding the rotated file");
    assert_eq!(read(&rotation::name(&path, 1)), "aaaa\nbbbb\n");
    assert_eq!(read(&path), "cccc\n");
}

#[test]
fn the_directory_is_made_one_level_deep_and_no_further() {
    let base = directory("mkdir");
    let one = base.join("logs").join("oxrtc.log");
    FileSink::open(&one, 0, 7).unwrap();
    assert!(one.exists());
    let two = base.join("a").join("b").join("oxrtc.log");
    let error = FileSink::open(&two, 0, 7).unwrap_err();
    assert!(error.to_string().contains("oxrtc.log"), "the path is named: {error}");
}

#[test]
fn a_file_that_cannot_be_opened_is_an_error_naming_the_path() {
    let dir = directory("refused");
    // A directory where the file should be.
    let path = dir.join("oxrtc.log");
    std::fs::create_dir(&path).unwrap();
    let error = FileSink::open(&path, 0, 7).unwrap_err().to_string();
    assert!(error.starts_with("cannot open the log file"), "{error}");
    assert!(error.contains("oxrtc.log"), "{error}");
}

#[test]
fn a_file_renamed_by_an_external_rotation_is_reopened_without_losing_or_repeating_a_line() {
    let dir = directory("reopen");
    let path = dir.join("oxrtc.log");
    let moved = dir.join("oxrtc.log.1");
    let mut sink = FileSink::open(&path, 0, 7).unwrap();
    write(&mut sink, &["one", "two"]);
    std::fs::rename(&path, &moved).unwrap();
    // Until the signal the lines follow the renamed file (nothing lost) ...
    write(&mut sink, &["three"]);
    sink.reopen().unwrap();
    // ... and after it they go to a new file at the old name.
    write(&mut sink, &["four", "five"]);
    assert_eq!(read(&moved), "one\ntwo\nthree\n");
    assert_eq!(read(&path), "four\nfive\n");
}

#[test]
fn a_reopen_that_fails_keeps_the_old_handle() {
    let dir = directory("reopen-fails");
    let path = dir.join("oxrtc.log");
    let mut sink = FileSink::open(&path, 0, 7).unwrap();
    write(&mut sink, &["one"]);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let error = sink.reopen().unwrap_err().to_string();
    assert!(error.contains("oxrtc.log"), "{error}");
    write(&mut sink, &["two"]);
}

#[test]
fn a_refused_rotation_writes_on_and_says_so_once() {
    let dir = directory("refused-rotation");
    let path = dir.join("oxrtc.log");
    // `.1` is a directory with something in it: it cannot be removed as a file.
    let blocker = rotation::name(&path, 1);
    std::fs::create_dir(&blocker).unwrap();
    std::fs::write(blocker.join("x"), "x").unwrap();
    let mut sink = FileSink::open(&path, 10, 1).unwrap();
    write(&mut sink, &["aaaa", "bbbb", "cccc", "dddd"]);
    assert_eq!(read(&path), "aaaa\nbbbb\ncccc\ndddd\n", "no line lost");
    let said = sink.take_notice().expect("said");
    assert!(said.contains("cannot rotate the log file") && said.contains("oxrtc.log"), "{said}");
    assert!(sink.take_notice().is_none(), "the next failure within a minute is not said again");
}

#[cfg(unix)]
#[test]
fn a_new_file_is_created_with_mode_0640() {
    use std::os::unix::fs::PermissionsExt;
    let path = directory("mode").join("oxrtc.log");
    FileSink::open(&path, 0, 7).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode & 0o600, 0o600, "{mode:o}");
    assert_eq!(mode & 0o020, 0, "no write for the group: {mode:o}");
    assert_eq!(mode & 0o007, 0, "nothing for others: {mode:o}");
}

#[test]
fn keep_is_capped() {
    let path = directory("cap").join("oxrtc.log");
    let sink = FileSink::open(&path, 10, 1_000_000).unwrap();
    assert_eq!(sink.keep, MAX_KEEP);
}

/// Docker images set `log.file: /dev/stdout` and `/dev/null`: as root a
/// rotation would rename the device away.
#[cfg(unix)]
#[test]
fn a_device_is_written_to_and_never_rotated() {
    let mut sink = FileSink::open(Path::new("/dev/null"), 1, 1).unwrap();
    for _ in 0..3 {
        sink.write_line(b"a line\n").unwrap();
    }
    assert_eq!(sink.take_notice(), None);
}

#[test]
fn a_probe_says_what_an_open_would_refuse_and_creates_nothing() {
    let root = std::env::temp_dir().join(format!("oxrtc-logprobe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    assert!(probe(&root).unwrap_err().to_string().contains("cannot open the log file"), "a directory");
    assert!(probe(&root.join("a/b/o.log")).is_err(), "two levels short");
    assert!(probe(Path::new("")).is_err());
    probe(&root.join("o.log")).unwrap();
    probe(&root.join("made/o.log")).unwrap();
    probe(Path::new("o.log")).unwrap();
    assert!(!root.join("o.log").exists() && !root.join("made").exists(), "nothing created");
    std::fs::remove_dir_all(root).unwrap();
}

/// `log.file: NUL` is Windows' `/dev/null`: what an open takes, a probe takes.
#[cfg(windows)]
#[test]
fn a_windows_device_is_probed_as_it_is_opened() {
    for name in ["NUL", "nul"] {
        let opened = FileSink::open(Path::new(name), 1, 1).map(|mut sink| sink.write_line(b"x\n").is_ok());
        let probed = probe(Path::new(name));
        assert_eq!(opened.is_ok(), probed.is_ok(), "{name}: open {opened:?}, probe {probed:?}");
        assert!(opened.unwrap(), "{name}");
    }
}
