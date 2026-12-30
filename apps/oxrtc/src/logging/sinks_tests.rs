use std::io::Write;
use std::path::Path;

use oxrtc_logsink::format::Format;
use oxrtc_logsink::time::TimeStyle;

use super::*;

fn section(output: Option<&str>, destinations: Option<&[&str]>) -> LogSection {
    LogSection {
        output: output.map(str::to_owned),
        destinations: destinations.map(|d| d.iter().map(|s| (*s).to_owned()).collect()),
        ..LogSection::default()
    }
}

fn file(path: &str, max_bytes: u64, keep: u32) -> Destination {
    Destination::File { path: PathBuf::from(path), max_bytes, keep }
}

#[test]
fn nothing_said_is_standard_output() {
    assert_eq!(destinations(&section(None, None)), (vec![Destination::Stdout], vec![]));
}

#[test]
fn go2rtcs_output_values_are_read() {
    let pick = |text: &str| destinations(&section(Some(text), None)).0;
    assert_eq!(pick("stdout"), [Destination::Stdout]);
    assert_eq!(pick("STDERR"), [Destination::Stderr]);
    assert_eq!(pick("file"), [file(DEFAULT_FILE, 0, 7)]);
    assert_eq!(pick("file:/var/log/o.log"), [file("/var/log/o.log", 0, 7)]);
    // A Windows path keeps its drive letter.
    assert_eq!(pick("file:C:\\logs\\o.log"), [file("C:\\logs\\o.log", 0, 7)]);
    assert_eq!(pick(""), [], "an empty output is the ring only");
}

#[test]
fn mediamtxs_list_is_read_and_log_file_names_the_file() {
    let mut s = section(None, Some(&["stdout", "file"]));
    s.file = Some("x.log".into());
    s.file_max_mib = 2;
    s.file_keep = 3;
    assert_eq!(destinations(&s).0, [Destination::Stdout, file("x.log", 2 * 1024 * 1024, 3)]);
    assert_eq!(destinations(&section(None, Some(&[]))).0, [], "an empty list is no sink");
}

#[test]
fn both_keys_write_to_both_and_a_repeat_once() {
    let got = destinations(&section(Some("stderr"), Some(&["stdout", "stderr"]))).0;
    assert_eq!(got, [Destination::Stderr, Destination::Stdout]);
}

#[test]
fn a_name_that_is_not_a_destination_is_said_and_standard_output_stands_if_none_is_left() {
    let (got, said) = destinations(&section(None, Some(&["syslog", "nowhere"])));
    assert_eq!(got, [Destination::Stdout]);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("log.destinations") && said[0].contains("syslog") && said[0].contains(NAMES), "{said:?}");
    // The valid ones are kept.
    let (got, said) = destinations(&section(None, Some(&["file", "bogus"])));
    assert_eq!((got, said.len()), (vec![file(DEFAULT_FILE, 0, 7)], 1));
    // `stdout:x` is not stdout.
    assert_eq!(destinations(&section(Some("stdout:x"), None)).1.len(), 1);
}

fn directory(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("oxrtc-sinkset-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

/// A standard-output stand-in that records into memory.
struct Memory(Arc<Mutex<Vec<u8>>>);

impl Write for Memory {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn set() -> (Arc<SinkSet>, Arc<Mutex<Vec<u8>>>, Arc<Style>) {
    let out = Arc::new(Mutex::new(Vec::new()));
    let style = Arc::new(Style::default());
    (set_on(&out, Terminal::default(), &style), out, style)
}

/// A set whose standard output is `out`, opened anew each time it is asked.
fn set_on(out: &Arc<Mutex<Vec<u8>>>, terminal: Terminal, style: &Arc<Style>) -> Arc<SinkSet> {
    let out = out.clone();
    let standard = move || Ok(Box::new(Plain(Memory(out.clone()))) as Box<dyn Sink>);
    SinkSet::new(Box::new(standard), terminal, style).unwrap()
}

#[test]
fn standard_output_left_and_brought_back_is_the_same_place() {
    // The Windows service's `stdout` is its file: a reload that leaves it and
    // returns must not write to a console that does not exist.
    let (set, out, style) = set();
    set.commit(set.plan(&[], &style).unwrap());
    emit(&set, "nowhere");
    set.commit(set.plan(&[Destination::Stdout], &style).unwrap());
    emit(&set, "back");
    set.shutdown();
    assert_eq!(String::from_utf8(out.lock().unwrap().clone()).unwrap(), "back\n");
}

#[test]
fn the_colour_of_the_empty_format_reaches_terminals_only() {
    let terminal = Terminal { is_terminal: true, stderr_terminal: false, no_color: false, ansi: true };
    let out = Arc::new(Mutex::new(Vec::new()));
    let style = Arc::new(Style::default());
    let set = set_on(&out, terminal, &style);
    let path = directory("colour").join("o.log");
    let both = [Destination::Stdout, Destination::File { path: path.clone(), max_bytes: 0, keep: 1 }];
    set.commit(set.plan(&both, &style).unwrap());
    let painted = "\u{1b}[90m10:00\u{1b}[0m hello";
    // Chosen for the terminal: the file takes the line without its colours.
    style.set(Format::Color, TimeStyle::Default, true);
    emit(&set, painted);
    // Asked for by name: go2rtc paints whatever the output is.
    style.set(Format::Color, TimeStyle::Default, false);
    emit(&set, painted);
    set.shutdown();
    assert_eq!(read(&path), format!("10:00 hello\n{painted}\n"));
    assert_eq!(String::from_utf8(out.lock().unwrap().clone()).unwrap(), format!("{painted}\n{painted}\n"));
}

fn emit(set: &Arc<SinkSet>, line: &str) {
    let mut fan = Fanout(set.clone()).make_writer();
    fan.write_all(format!("{line}\n").as_bytes()).unwrap();
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn a_line_goes_to_every_sink_in_force() {
    let dir = directory("fan");
    let path = dir.join("o.log");
    let (set, out, style) = set();
    let wanted = [Destination::Stdout, file(path.to_str().unwrap(), 0, 7)];
    set.commit(set.plan(&wanted, &style).unwrap());
    assert_eq!(set.keys().len(), 2);
    emit(&set, "to both");
    set.shutdown();
    assert_eq!(String::from_utf8(out.lock().unwrap().clone()).unwrap(), "to both\n");
    assert_eq!(read(&path), "to both\n");
}

#[test]
fn a_destination_that_did_not_change_keeps_its_sink_and_one_that_went_away_writes_out_what_it_holds() {
    let dir = directory("keep");
    let path = dir.join("o.log");
    let (set, out, style) = set();
    let both = [Destination::Stdout, file(path.to_str().unwrap(), 0, 7)];
    set.commit(set.plan(&both, &style).unwrap());
    emit(&set, "one");
    // The reload drops the file and keeps standard output (the same queue).
    let planned = set.plan(&[Destination::Stdout], &style).unwrap();
    assert!(matches!(planned.entries.as_slice(), [Entry::Keep(_)]), "the stdout sink is kept, not reopened");
    set.commit(planned);
    emit(&set, "two");
    set.shutdown();
    assert_eq!(String::from_utf8(out.lock().unwrap().clone()).unwrap(), "one\ntwo\n");
    // The file kept `one`; it was never written `two`. The retired sink
    // flushes on its own thread: wait for it.
    for _ in 0..200 {
        if read(&path) == "one\n" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(read(&path), "one\n");
}

#[test]
fn a_file_that_cannot_be_opened_fails_the_plan_naming_it_and_changes_nothing() {
    let dir = directory("refused");
    let blocked = dir.join("o.log");
    std::fs::create_dir(&blocked).unwrap();
    let (set, out, style) = set();
    let error = set.plan(&[Destination::Stdout, file(blocked.to_str().unwrap(), 0, 7)], &style).err().unwrap();
    assert!(error.contains("cannot open the log file") && error.contains("o.log"), "{error}");
    assert_eq!(set.keys(), ["stdout"], "the old sinks stay");
    emit(&set, "still here");
    set.shutdown();
    assert_eq!(String::from_utf8(out.lock().unwrap().clone()).unwrap(), "still here\n");
}

#[test]
fn no_destination_is_the_ring_only_and_a_write_is_a_no_op() {
    let (set, out, style) = set();
    set.commit(set.plan(&[], &style).unwrap());
    emit(&set, "nowhere");
    set.shutdown();
    assert!(out.lock().unwrap().is_empty());
}

#[test]
fn a_file_renamed_from_outside_is_reopened_and_no_line_is_lost_or_repeated() {
    let dir = directory("reopen");
    let path = dir.join("o.log");
    let moved = dir.join("o.log.1");
    let (set, _out, style) = set();
    set.commit(set.plan(&[file(path.to_str().unwrap(), 0, 7)], &style).unwrap());
    emit(&set, "one");
    emit(&set, "two");
    wait_for(&path, "one\ntwo\n");
    std::fs::rename(&path, &moved).unwrap();
    emit(&set, "three");
    wait_for(&moved, "one\ntwo\nthree\n");
    assert_eq!(set.reopen(), 1);
    emit(&set, "four");
    wait_for(&path, "four\n");
    set.shutdown();
    assert_eq!(read(&moved), "one\ntwo\nthree\n");
    assert_eq!(read(&path), "four\n");
}

fn wait_for(path: &Path, want: &str) {
    for _ in 0..300 {
        if read(path) == want {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(read(path), want);
}

#[test]
fn rotation_happens_in_the_writer_thread_and_the_ring_of_names_is_logrotates() {
    let dir = directory("rotate");
    let path = dir.join("o.log");
    let (set, _out, style) = set();
    // 1 MiB cannot be written in a unit test: the limit is set in bytes.
    set.commit(set.plan(&[file(path.to_str().unwrap(), 20, 2)], &style).unwrap());
    for n in 0..8 {
        emit(&set, &format!("line {n}"));
    }
    set.shutdown();
    assert_eq!(read(&path), "line 6\nline 7\n");
    assert_eq!(read(&dir.join("o.log.1")), "line 4\nline 5\n");
    assert_eq!(read(&dir.join("o.log.2")), "line 2\nline 3\n");
    assert!(!dir.join("o.log.3").exists());
}
