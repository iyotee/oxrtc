//! The store over a tree of small files whose "header" is their own text:
//! `duration_ms run number`. What a real segment says is proven in
//! `oxrtc-mp4`, against MediaMTX.

use std::sync::atomic::AtomicBool;

use super::*;
use crate::header::Run;
use crate::{Container, Platform};

struct Text;

impl Probe for Text {
    fn probe(&self, path: &Path) -> Option<Header> {
        let text = std::fs::read_to_string(path).ok()?;
        let mut words = text.split_whitespace().map(|w| w.parse::<u64>().ok());
        let (ms, run, number) = (words.next()??, words.next()??, words.next()??);
        let run = Run { stream_id: [u8::try_from(run).ok()?; 16], number };
        Some(Header { duration: Duration::from_millis(ms), tracks: 1, run: Some(run) })
    }
}

const BASE: u64 = 1_796_000_000;

fn at(second: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(BASE + second)
}

fn template(root: &Path) -> PathTemplate {
    let text = format!("{}/%path/%s", root.display());
    PathTemplate::parse_for(&text, Container::Fmp4, Platform::Unix).unwrap()
}

fn store_with(templates: Vec<PathTemplate>, limits: StoreLimits) -> Store {
    Store::new(templates, TimeZone::UTC, Arc::new(Text), limits)
}

fn store(root: &Path) -> Store {
    store_with(vec![template(root)], StoreLimits::default())
}

fn record(root: &Path, stream: &str, second: u64, text: &str) -> PathBuf {
    let path = template(root).encode(stream, at(second), &TimeZone::UTC).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

/// Spans as (second of the start, seconds).
fn spans(store: &Store, start: Option<u64>, end: Option<u64>) -> Vec<(u64, u64)> {
    let start = start.map(|s| Moment { time: at(s), offset_s: 0 });
    let found = store.list("cam", start, end.map(at));
    found.iter().map(|s| (s.start.time.duration_since(at(0)).unwrap().as_secs(), s.duration.as_secs())).collect()
}

#[test]
fn lists_reads_once_and_reads_again_what_changed() {
    let dir = tempfile::tempdir().unwrap();
    record(dir.path(), "cam", 0, "10000 1 0");
    record(dir.path(), "cam", 10, "10000 1 1");
    let last = record(dir.path(), "cam", 30, "10000 2 0");
    record(dir.path(), "other", 0, "5000 3 0");
    let store = store(dir.path());

    assert_eq!(spans(&store, None, None), [(0, 20), (30, 10)]);
    assert_eq!(store.stats().reads, 3, "the other stream's file is not read");
    assert_eq!(spans(&store, None, None), [(0, 20), (30, 10)]);
    assert_eq!(spans(&store, Some(12), Some(35)), [(12, 8), (30, 5)]);
    assert_eq!(store.stats().reads, 3, "nothing changed");

    std::fs::write(&last, "12000 2 0 and longer").unwrap();
    assert_eq!(spans(&store, None, None), [(0, 20), (30, 12)]);
    assert_eq!(store.stats().reads, 4);

    assert_eq!(store.list("nobody", None, None), []);
    assert_eq!(store.list("..", None, None), []);
}

#[test]
fn a_file_that_says_nothing_is_passed_over() {
    let dir = tempfile::tempdir().unwrap();
    record(dir.path(), "cam", 0, "10000 1 0");
    record(dir.path(), "cam", 2, "");
    record(dir.path(), "cam", 20, "10000 1 2");
    let store = store(dir.path());

    // The empty file is the last to start by 3 s: the one before answers.
    assert_eq!(spans(&store, Some(3), None), [(3, 7), (20, 10)]);
    assert_eq!(spans(&store, None, None), [(0, 10), (20, 10)]);
    assert_eq!(store.segments("cam").iter().filter(|s| s.header.is_none()).count(), 1);
}

#[test]
fn a_range_reads_only_the_files_it_looks_at() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..20 {
        record(dir.path(), "cam", n * 10, &format!("10000 1 {n}"));
    }
    let store = store(dir.path());
    assert_eq!(spans(&store, Some(105), Some(125)), [(105, 20)]);
    assert_eq!(store.stats().reads, 3);
}

#[test]
fn streams_their_weight_and_the_recorder() {
    let dir = tempfile::tempdir().unwrap();
    record(dir.path(), "b", 0, "10000 1 0");
    record(dir.path(), "a", 5, "10000 2 0");
    let open = record(dir.path(), "a", 15, "2000 2 1");
    let store = store(dir.path());
    store.opened(&open);

    let streams = store.streams();
    let names: Vec<_> = streams.iter().map(|s| (s.name.as_str(), s.recording, s.usage.segments)).collect();
    assert_eq!(names, [("a", true, 2), ("b", false, 1)]);
    let a = streams.first().unwrap();
    assert_eq!((a.first.time, a.last.time, a.usage.bytes), (at(5), at(17), 17));
    assert_eq!(store.usage(), Usage { bytes: 26, segments: 3 });
    assert_eq!(store.stats().reads, 2, "one file a stream");

    // Grown, then complete: read once at the close and not at the next list.
    std::fs::write(&open, "9000 2 1 closed").unwrap();
    store.closed(&open);
    assert_eq!(store.usage_of("a"), Usage { bytes: 24, segments: 2 });
    let reads = store.stats().reads;
    let a = store.streams().into_iter().next().unwrap();
    assert_eq!((a.last.time, a.recording, store.stats().reads), (at(24), false, reads));

    std::fs::remove_file(&open).unwrap();
    store.removed(&open);
    assert_eq!(store.usage_of("a"), Usage { bytes: 9, segments: 1 });
    assert_eq!(store.usage(), Usage { bytes: 18, segments: 2 });
}

#[test]
fn a_header_patched_without_a_new_time_is_read_again_at_the_close() {
    let dir = tempfile::tempdir().unwrap();
    let path = record(dir.path(), "cam", 0, "1000 1 0");
    let store = store(dir.path());
    store.opened(&path);
    assert_eq!(spans(&store, None, None), [(0, 1)]);

    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::write(&path, "7000 1 0").unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    store.closed(&path);
    assert_eq!(spans(&store, None, None), [(0, 7)]);
}

#[test]
fn each_template_once_and_within_bounds() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..40 {
        record(dir.path(), "cam", n * 10, &format!("10000 1 {n}"));
    }
    let twice = store_with(vec![template(dir.path()), template(dir.path())], StoreLimits::default());
    assert_eq!(twice.segments("cam").len(), 40);
    assert_eq!(spans(&twice, None, None), [(0, 400)]);

    let walk = WalkLimits { entries: 10, ..WalkLimits::default() };
    let small = StoreLimits { walk, index: 4, readers: 1 };
    let small = store_with(vec![template(dir.path())], small);
    assert_eq!(small.segments("cam").len(), 10);
    assert!(small.stats().truncated_walks > 0);
    assert!(small.state().cache.len() <= 4);
}

#[test]
fn warm_up_reads_what_no_request_has() {
    let dir = tempfile::tempdir().unwrap();
    record(dir.path(), "cam", 0, "10000 1 0");
    record(dir.path(), "other", 0, "10000 2 0");
    let store = store(dir.path());
    assert_eq!(store.warm_up(0, &AtomicBool::new(true)), 0);
    assert_eq!(store.warm_up(1000, &AtomicBool::new(false)), 2);
    assert_eq!(store.stats().reads, 2);
    assert_eq!(spans(&store, None, None), [(0, 10)]);
    assert_eq!(store.stats().reads, 2);
}
