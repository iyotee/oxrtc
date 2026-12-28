//! The watcher: the tracker's decision under every sequence of stamps and
//! times, then the same decision over real files and the writers real
//! editors are (rewrite in place, write beside and rename over, delete and
//! create, touch only, a link swapped).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use oxrtc_api::config::Layer;
use proptest::prelude::*;

use super::track::{Entry, MAX_WAIT, Seen, Tracker, Verdict};
use super::watch::{Poll, WatchSettings, Watcher};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn seen(len: u64) -> Entry {
    (PathBuf::from("a.yaml"), Some(Seen { len, modified: None, identity: None, real: None }))
}

fn gone() -> Entry {
    (PathBuf::from("a.yaml"), None)
}

const SETTLE: Duration = Duration::from_millis(300);
const INTERVAL: Duration = Duration::from_millis(1_000);

#[test]
fn nothing_moved_is_idle() {
    let mut tracker = Tracker::new(vec![seen(1)]);
    for at in [0, 500, 1_000, 60_000] {
        assert_eq!(tracker.observe(ms(at), &[seen(1)], SETTLE, INTERVAL), Verdict::Idle);
    }
}

#[test]
fn a_change_waits_for_the_settle_time_then_asks_once() {
    let mut tracker = Tracker::new(vec![seen(1)]);
    assert_eq!(tracker.observe(ms(0), &[seen(2)], SETTLE, INTERVAL), Verdict::Waiting, "first seen");
    assert_eq!(tracker.observe(ms(200), &[seen(2)], SETTLE, INTERVAL), Verdict::Waiting, "not 300 ms yet");
    assert_eq!(tracker.observe(ms(300), &[seen(2)], SETTLE, INTERVAL), Verdict::Reload);
    tracker.loaded(ms(300), vec![seen(2)], true);
    assert_eq!(tracker.observe(ms(800), &[seen(2)], SETTLE, INTERVAL), Verdict::Idle);
}

#[test]
fn a_file_still_being_written_is_not_read() {
    let mut tracker = Tracker::new(vec![seen(0)]);
    // One more byte every 10 ms for 3 s, looked at every 100 ms: never settled.
    for step in 0..30 {
        let at = step * 100;
        assert_eq!(tracker.observe(ms(at), &[seen(step + 1)], SETTLE, INTERVAL), Verdict::Waiting, "at {at} ms");
    }
    assert_eq!(tracker.observe(ms(3_000), &[seen(30)], SETTLE, INTERVAL), Verdict::Waiting, "settling");
    assert_eq!(tracker.observe(ms(3_300), &[seen(30)], SETTLE, INTERVAL), Verdict::Reload);
}

#[test]
fn a_writer_that_never_stops_is_waited_out_then_read_as_it_is() {
    let mut tracker = Tracker::new(vec![seen(0)]);
    let mut asked = None;
    for step in 0..200u64 {
        let at = step * 100;
        if tracker.observe(ms(at), &[seen(step + 1)], SETTLE, INTERVAL) == Verdict::Reload {
            asked = Some(at);
            break;
        }
    }
    let at = asked.expect("a file written for 20 s is read at the bound");
    assert_eq!(Duration::from_millis(at), MAX_WAIT, "the first change was seen at 0 ms");
}

#[test]
fn a_file_that_is_gone_is_not_a_change_and_its_return_is() {
    let mut tracker = Tracker::new(vec![seen(1)]);
    assert_eq!(tracker.gone(&[gone()]), [PathBuf::from("a.yaml")]);
    for at in [0, 1_000, 5_000, 60_000] {
        assert_eq!(tracker.observe(ms(at), &[gone()], SETTLE, INTERVAL), Verdict::Idle, "gone at {at} ms");
    }
    assert_eq!(tracker.observe(ms(61_000), &[seen(7)], SETTLE, INTERVAL), Verdict::Waiting);
    assert_eq!(tracker.observe(ms(61_300), &[seen(7)], SETTLE, INTERVAL), Verdict::Reload);
}

#[test]
fn the_same_stamp_after_a_delete_is_still_no_change() {
    let mut tracker = Tracker::new(vec![seen(1)]);
    assert_eq!(tracker.observe(ms(0), &[gone()], SETTLE, INTERVAL), Verdict::Idle);
    assert_eq!(tracker.observe(ms(500), &[seen(1)], SETTLE, INTERVAL), Verdict::Idle);
}

#[test]
fn two_reloads_are_never_closer_than_the_interval() {
    let mut tracker = Tracker::new(vec![seen(1)]);
    assert_eq!(tracker.observe(ms(0), &[seen(2)], SETTLE, INTERVAL), Verdict::Waiting);
    assert_eq!(tracker.observe(ms(300), &[seen(2)], SETTLE, INTERVAL), Verdict::Reload);
    tracker.loaded(ms(300), vec![seen(2)], true);
    assert_eq!(tracker.observe(ms(400), &[seen(3)], SETTLE, INTERVAL), Verdict::Waiting);
    assert_eq!(tracker.observe(ms(900), &[seen(3)], SETTLE, INTERVAL), Verdict::Waiting, "settled, interval not out");
    assert_eq!(tracker.observe(ms(1_300), &[seen(3)], SETTLE, INTERVAL), Verdict::Reload);
}

#[test]
fn a_change_back_to_what_is_loaded_cancels_the_wait() {
    let mut tracker = Tracker::new(vec![seen(1)]);
    assert_eq!(tracker.observe(ms(0), &[seen(2)], SETTLE, INTERVAL), Verdict::Waiting);
    assert_eq!(tracker.observe(ms(100), &[seen(1)], SETTLE, INTERVAL), Verdict::Idle);
    assert_eq!(tracker.observe(ms(10_000), &[seen(1)], SETTLE, INTERVAL), Verdict::Idle);
}

proptest! {
    /// Any sequence of stamps and times: a reload only on stamps that are not
    /// the loaded ones, never two closer than the interval, and an idle
    /// tracker once a stamp stays.
    #[test]
    fn the_verdicts_hold_under_any_sequence(
        steps in proptest::collection::vec((0u64..2_000, 0u64..4), 0..80),
        settle in 0u64..1_000,
        interval in 0u64..3_000,
    ) {
        let (settle, interval) = (ms(settle), ms(interval));
        let stamp = |variant: u64| if variant == 3 { gone() } else { seen(variant) };
        let mut tracker = Tracker::new(vec![seen(0)]);
        let mut loaded = vec![seen(0)];
        let mut at = 0u64;
        let mut last_reload: Option<u64> = None;
        let mut last_stamp = seen(0);
        for (advance, variant) in steps {
            at += advance;
            last_stamp = stamp(variant);
            let now = [last_stamp.clone()];
            let verdict = tracker.observe(ms(at), &now, settle, interval);
            if verdict == Verdict::Reload {
                // Never on stamps that are what is loaded (a vanished file counts as it was).
                let effective = if now[0].1.is_none() { loaded.clone() } else { now.to_vec() };
                prop_assert_ne!(&effective, &loaded, "a reload on the stamps already loaded");
                if let Some(before) = last_reload {
                    prop_assert!(ms(at - before) >= interval, "two reloads {} ms apart", at - before);
                }
                last_reload = Some(at);
                loaded = effective.clone();
                tracker.loaded(ms(at), effective, true);
            }
        }
        // A stamp that stays is eventually loaded: one look a second for
        // 30 s ends idle, whatever came before.
        let mut verdict = Verdict::Waiting;
        for _ in 0..=30 {
            at += 1_000;
            verdict = tracker.observe(ms(at), &[last_stamp.clone()], settle, interval);
            if verdict == Verdict::Reload {
                let effective = if last_stamp.1.is_none() { loaded.clone() } else { vec![last_stamp.clone()] };
                loaded = effective.clone();
                tracker.loaded(ms(at), effective, true);
            }
        }
        prop_assert_eq!(verdict, Verdict::Idle);
    }
}

// ---- the real files ----

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A directory of its own with one configuration file in it.
struct Dir {
    dir: PathBuf,
    file: PathBuf,
}

impl Dir {
    fn new(text: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("oxrtc-watch-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("directory");
        let file = dir.join("oxrtc.yaml");
        std::fs::write(&file, text).expect("file");
        Self { dir, file }
    }

    fn watcher(&self) -> Watcher {
        Watcher::new(&[Layer::File(self.file.clone())])
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// No settle time and no interval: what is left is what a stamp says.
fn quick() -> WatchSettings {
    WatchSettings { watch: true, poll: ms(100), settle: Duration::ZERO, interval: Duration::ZERO }
}

/// Looks until a reload is asked or `looks` looks have passed.
fn until_reload(watcher: &mut Watcher, looks: usize) -> bool {
    for _ in 0..looks {
        if let Poll::Reload(snapshot) = watcher.poll(&quick()) {
            watcher.adopt(snapshot);
            return true;
        }
    }
    false
}

#[test]
fn a_file_nobody_touched_is_never_asked_for() {
    let dir = Dir::new("log: {level: warn}\n");
    let mut watcher = dir.watcher();
    assert!(!until_reload(&mut watcher, 20));
}

#[test]
fn a_rewrite_in_place_is_asked_for_once() {
    let dir = Dir::new("log: {level: warn}\n");
    let mut watcher = dir.watcher();
    std::fs::write(&dir.file, "log: {level: debug}\n").expect("rewrite");
    assert!(until_reload(&mut watcher, 5), "the new bytes are loaded");
    assert!(!until_reload(&mut watcher, 20), "and once");
}

#[test]
fn a_touch_with_the_same_bytes_is_no_reload() {
    let dir = Dir::new("log: {level: warn}\n");
    let mut watcher = dir.watcher();
    std::fs::write(&dir.file, "log: {level: warn}\n").expect("same bytes");
    // The same length may leave the modification time as it was on a coarse
    // clock: make it move.
    let file = std::fs::OpenOptions::new().write(true).open(&dir.file).expect("open");
    file.set_modified(std::time::SystemTime::now() + ms(5_000)).expect("touch");
    drop(file);
    assert!(!until_reload(&mut watcher, 20), "a touch changes no byte");
}

#[test]
fn write_beside_and_rename_over_is_asked_for_once() {
    let dir = Dir::new("log: {level: warn}\n");
    let mut watcher = dir.watcher();
    let beside = dir.dir.join("oxrtc.yaml.tmp");
    std::fs::write(&beside, "log: {level: debug}\n").expect("beside");
    std::fs::rename(&beside, &dir.file).expect("rename over");
    assert!(until_reload(&mut watcher, 5));
    assert!(!until_reload(&mut watcher, 20));
}

#[test]
fn delete_then_create_is_one_reload_and_the_gap_is_none() {
    let dir = Dir::new("log: {level: warn}\n");
    let mut watcher = dir.watcher();
    std::fs::remove_file(&dir.file).expect("delete");
    assert!(!until_reload(&mut watcher, 20), "a vanished file stops nothing and reloads nothing");
    std::fs::write(&dir.file, "log: {level: debug}\n").expect("create");
    assert!(until_reload(&mut watcher, 5), "its return is a change");
}

#[test]
fn a_deleted_file_put_back_as_it_was_is_no_reload() {
    let dir = Dir::new("log: {level: warn}\n");
    let mut watcher = dir.watcher();
    std::fs::remove_file(&dir.file).expect("delete");
    assert!(!until_reload(&mut watcher, 5));
    std::fs::write(&dir.file, "log: {level: warn}\n").expect("same bytes back");
    assert!(!until_reload(&mut watcher, 20), "the bytes are the ones loaded");
}

#[test]
fn a_reload_by_another_trigger_is_not_asked_for_again() {
    let dir = Dir::new("log: {level: warn}\n");
    let mut watcher = dir.watcher();
    std::fs::write(&dir.file, "log: {level: debug}\n").expect("rewrite");
    // `POST /api/reload` took the snapshot, loaded, adopted it.
    let snapshot = watcher.snapshot();
    watcher.adopt(snapshot);
    assert!(!until_reload(&mut watcher, 20), "the watcher finds the file already loaded");
}

#[cfg(unix)]
#[test]
fn a_link_swapped_for_another_file_is_a_change() {
    let dir = Dir::new("");
    let (one, two, link) = (dir.dir.join("one.yaml"), dir.dir.join("two.yaml"), dir.dir.join("link.yaml"));
    std::fs::write(&one, "log: {level: warn}\n").expect("one");
    std::fs::write(&two, "log: {level: debug}\n").expect("two");
    std::os::unix::fs::symlink(&one, &link).expect("link");
    let mut watcher = Watcher::new(&[Layer::File(link.clone())]);
    // Kubernetes' way: a new link beside, renamed over the old one.
    let beside = dir.dir.join("link.new");
    std::os::unix::fs::symlink(&two, &beside).expect("new link");
    std::fs::rename(&beside, &link).expect("swap");
    assert!(until_reload(&mut watcher, 5));
}

#[test]
fn the_settings_are_the_apps() {
    let (config, _) =
        oxrtc_api::config::parse("app: {watch: false, watch_poll_ms: 250, watch_settle_ms: 40}\n").unwrap();
    let settings = WatchSettings::of(&config.app);
    assert!(!settings.watch);
    assert_eq!((settings.poll, settings.settle, settings.interval), (ms(250), ms(40), ms(1_000)));
}

/// A file replaced by a FIFO with no writer: opening it never returns, and
/// the watcher looks with its lock held. The look must come back.
#[cfg(unix)]
#[test]
fn a_file_replaced_by_a_fifo_does_not_hang_the_watcher() {
    let dir = Dir::new("log: {level: warn}\n");
    let mut watcher = dir.watcher();
    std::fs::remove_file(&dir.file).expect("remove");
    let made = std::process::Command::new("mkfifo").arg(&dir.file).status();
    if !made.is_ok_and(|status| status.success()) {
        return; // no mkfifo here: nothing to prove
    }
    let (done, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let looked = until_reload(&mut watcher, 5);
        let _ = done.send(looked);
    });
    let looked = answer.recv_timeout(Duration::from_secs(10)).expect("the look came back");
    assert!(looked, "the path changed from a file to a FIFO: that is a change to read");
}
