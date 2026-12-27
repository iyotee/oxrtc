//! The engine, with fake components and a real file: failure isolation,
//! retry at the next reload, pending restart for what nobody claims, a bad
//! file that changes nothing, `?check`, ordering.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use oxrtc_api::ReloadReport;
use oxrtc_api::config::{Layer, load_layers_tree};

use super::{Applied, Change, Component, Engine, Prepared, Refusal, Trigger};

/// A configuration file in a directory of its own, removed with it.
struct File {
    path: PathBuf,
}

static NEXT: AtomicU32 = AtomicU32::new(0);

impl File {
    fn new(text: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("oxrtc-reload-{}-{n}.yaml", std::process::id()));
        std::fs::write(&path, text).expect("write the file");
        Self { path }
    }

    fn write(&self, text: &str) {
        std::fs::write(&self.path, text).expect("rewrite the file");
    }

    fn engine(&self) -> Engine {
        let layers = vec![Layer::File(self.path.clone())];
        let loaded = load_layers_tree(&layers).expect("the first file is good");
        Engine::new(layers, &loaded)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

const BASE: &str = "api: {token: t, listen: '127.0.0.1:0'}\n";

fn file(extra: &str) -> String {
    format!("{BASE}{extra}")
}

/// What a fake component saw and what it is told to do.
#[derive(Clone, Default)]
struct Probe {
    seen: Arc<Mutex<Vec<String>>>,
    fail: Arc<AtomicBool>,
    refuse: Arc<AtomicBool>,
}

impl Probe {
    fn seen(&self) -> Vec<String> {
        self.seen.lock().expect("lock").clone()
    }
}

struct Fake {
    name: &'static str,
    prefixes: &'static [&'static str],
    probe: Probe,
}

struct FakePrepared {
    name: &'static str,
    probe: Probe,
    old: Arc<oxrtc_api::config::Config>,
}

impl Prepared for FakePrepared {
    fn commit(self: Box<Self>) -> Applied {
        self.probe.seen.lock().expect("lock").push(format!("{}:commit", self.name));
        if self.probe.refuse.load(Ordering::Relaxed) {
            return Applied {
                refused: vec![Refusal { key: "app.reload_min_interval_ms".into(), error: "no room".into() }],
                baseline: Some(self.old),
            };
        }
        Applied::default()
    }
}

impl Component for Fake {
    fn name(&self) -> &'static str {
        self.name
    }

    fn prefixes(&self) -> &'static [&'static str] {
        self.prefixes
    }

    fn prepare(&self, change: &Change) -> Result<Box<dyn Prepared>, String> {
        let line = format!(
            "{}:prepare:{}:old={:?}:new={:?}",
            self.name,
            change.keys.join(","),
            change.old.app.reload_min_interval_ms,
            change.new.app.reload_min_interval_ms
        );
        self.probe.seen.lock().expect("lock").push(line);
        if self.probe.fail.load(Ordering::Relaxed) {
            return Err("boom rtsp://admin:hunter2@cam/x".into());
        }
        Ok(Box::new(FakePrepared { name: self.name, probe: self.probe.clone(), old: change.old.clone() }))
    }
}

fn fake(engine: &mut Engine, name: &'static str, prefixes: &'static [&'static str]) -> Probe {
    let probe = Probe::default();
    engine.register(Box::new(Fake { name, prefixes, probe: probe.clone() }));
    probe
}

fn run(engine: &mut Engine) -> ReloadReport {
    engine.run(Trigger::Api, false)
}

#[test]
fn an_unchanged_file_is_an_empty_report_and_asks_nobody() {
    let f = File::new(&file("app: {reload_min_interval_ms: 10}\n"));
    let mut engine = f.engine();
    let probe = fake(&mut engine, "app", &["app"]);
    let report = run(&mut engine);
    assert!(report.ok && report.applied.is_empty() && report.pending_restart.is_empty() && report.failed.is_empty());
    assert_eq!(report.trigger, "api");
    assert!(probe.seen().is_empty());
}

#[test]
fn a_claimed_change_is_prepared_then_committed_and_named_applied() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    let probe = fake(&mut engine, "app", &["app"]);
    f.write(&file("app: {reload_min_interval_ms: 10}\n"));
    let report = run(&mut engine);
    assert!(report.ok);
    assert_eq!(report.applied, ["app.reload_min_interval_ms"]);
    assert!(report.pending_restart.is_empty());
    assert_eq!(
        probe.seen(),
        ["app:prepare:app.reload_min_interval_ms:old=None:new=Some(10)", "app:commit"],
        "the delta is file to file, prepare before commit"
    );
}

#[test]
fn a_key_nobody_claims_is_pending_restart_in_every_report_until_it_is_back() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    let probe = fake(&mut engine, "app", &["app"]);
    f.write("api: {token: t, listen: '127.0.0.1:1'}\n");
    let report = run(&mut engine);
    assert_eq!(report.pending_restart, ["api.listen"]);
    assert!(report.applied.is_empty());
    assert!(probe.seen().is_empty(), "no component answers for it");
    // The same file again: still waiting, still named.
    assert_eq!(run(&mut engine).pending_restart, ["api.listen"]);
    // Put back what the server started with: nothing waits any more.
    f.write(&file(""));
    assert!(run(&mut engine).pending_restart.is_empty());
}

#[test]
fn a_bad_file_changes_nothing_and_the_next_good_one_applies_the_whole_delta() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    let probe = fake(&mut engine, "app", &["app"]);
    for (text, wants) in [
        ("api: [unclosed\n", "YAML"),
        ("log: {level: info}\n", "needs api.username"),
        ("api: {token: t, listen: 'nope'}\n", "api.listen"),
        ("api: {token: t, max_streams: hunter2}\napp: {reload_min_interval_ms: 10}\n", "api.max_streams"),
    ] {
        f.write(text);
        let report = run(&mut engine);
        assert!(!report.ok, "{text}");
        assert_eq!(report.failed.len(), 1, "{text}");
        assert_eq!(report.failed[0].component, "load");
        assert!(report.failed[0].error.contains(wants), "{}", report.failed[0].error);
        assert!(!report.failed[0].error.contains("hunter2"), "{}", report.failed[0].error);
        assert!(report.applied.is_empty());
    }
    assert!(probe.seen().is_empty(), "nothing was asked of anyone");
    f.write(&file("app: {reload_min_interval_ms: 10}\n"));
    let report = run(&mut engine);
    assert!(report.ok);
    assert_eq!(report.applied, ["app.reload_min_interval_ms"], "the delta is against the last GOOD file");
}

#[test]
fn a_component_that_cannot_prepare_is_reported_the_others_commit_and_it_is_asked_again() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    let broken = fake(&mut engine, "broken", &["app"]);
    let fine = fake(&mut engine, "fine", &["log.level"]);
    broken.fail.store(true, Ordering::Relaxed);
    f.write(&file("app: {reload_min_interval_ms: 10}\nlog: {level: debug}\n"));
    let report = run(&mut engine);
    assert!(!report.ok);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].component, "broken");
    assert_eq!(report.failed[0].keys, ["app.reload_min_interval_ms"]);
    assert!(report.failed[0].error.contains("boom") && !report.failed[0].error.contains("hunter2"));
    assert_eq!(report.applied, ["log.level"], "the other component took its share");
    assert!(fine.seen().iter().any(|l| l == "fine:commit"));
    assert_eq!(broken.seen().len(), 1);
    // The file did not move; the component is asked again, with the same old.
    let report = run(&mut engine);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(broken.seen().len(), 2);
    assert!(broken.seen()[1].contains("old=None:new=Some(10)"), "{:?}", broken.seen());
    assert_eq!(fine.seen().len(), 2, "the healthy one is not asked again: only its first prepare and commit");
    // It recovers: applied, and not asked a fourth time.
    broken.fail.store(false, Ordering::Relaxed);
    let report = run(&mut engine);
    assert!(report.ok, "{:?}", report.failed);
    assert_eq!(report.applied, ["app"], "a retry names the component's prefixes");
    assert_eq!(broken.seen().len(), 4);
    assert!(run(&mut engine).applied.is_empty());
    assert_eq!(broken.seen().len(), 4);
}

#[test]
fn a_part_refused_at_commit_stays_where_it_was_and_is_tried_again() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    let probe = fake(&mut engine, "app", &["app"]);
    probe.refuse.store(true, Ordering::Relaxed);
    f.write(&file("app: {reload_min_interval_ms: 10}\n"));
    let report = run(&mut engine);
    assert!(!report.ok);
    assert_eq!(report.failed[0].keys, ["app.reload_min_interval_ms"]);
    assert_eq!(report.failed[0].error, "no room");
    assert!(report.applied.is_empty(), "a refused key is not applied");
    probe.refuse.store(false, Ordering::Relaxed);
    let report = run(&mut engine);
    assert!(report.ok);
    let last = probe.seen().iter().rev().find(|l| l.contains("prepare")).cloned().expect("asked again");
    assert!(last.contains("old=None:new=Some(10)"), "the baseline stayed short of the candidate: {last}");
}

#[test]
fn check_runs_everything_and_commits_nothing() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    let probe = fake(&mut engine, "app", &["app"]);
    f.write(&file("app: {reload_min_interval_ms: 10}\napi_typo: 1\n"));
    let report = engine.run(Trigger::Api, true);
    assert!(report.check && report.ok);
    assert_eq!(report.applied, ["app.reload_min_interval_ms"], "what would be applied");
    assert_eq!(report.pending_restart, ["api_typo"]);
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert_eq!(probe.seen().len(), 1);
    assert!(!probe.seen().iter().any(|l| l.contains("commit")));
    // Nothing was kept: the real reload still sees the whole change.
    let report = run(&mut engine);
    assert_eq!(report.applied, ["app.reload_min_interval_ms"]);
    assert!(probe.seen().iter().any(|l| l == "app:commit"));
}

#[test]
fn a_check_that_fails_leaves_no_retry_behind() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    let probe = fake(&mut engine, "app", &["app"]);
    probe.fail.store(true, Ordering::Relaxed);
    f.write(&file("app: {reload_min_interval_ms: 10}\n"));
    assert!(!engine.run(Trigger::Api, true).ok);
    probe.fail.store(false, Ordering::Relaxed);
    f.write(&file(""));
    let report = run(&mut engine);
    assert!(report.ok && report.applied.is_empty(), "the file is what the server runs: no retry owed");
    assert_eq!(probe.seen().len(), 1);
}

#[test]
fn the_first_component_to_claim_a_path_has_it_alone() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    let first = fake(&mut engine, "first", &["app"]);
    let second = fake(&mut engine, "second", &["app.reload_min_interval_ms"]);
    f.write(&file("app: {reload_min_interval_ms: 10}\n"));
    run(&mut engine);
    assert_eq!(first.seen().len(), 2);
    assert!(second.seen().is_empty());
}

#[test]
fn the_sources_say_which_file_moved() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    let report = run(&mut engine);
    assert_eq!(report.sources.len(), 1);
    assert_eq!(report.sources[0].path, f.path.display().to_string());
    assert!(!report.sources[0].changed);
    f.write(&file("app: {reload_min_interval_ms: 10}\n"));
    assert!(run(&mut engine).sources[0].changed);
    assert!(!run(&mut engine).sources[0].changed, "the stamp is kept once the file is loaded");
}

#[test]
fn a_report_names_paths_and_never_a_value() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    f.write("api: {token: hunter2-new, listen: '127.0.0.1:0'}\nstreams: {a: ['rtsp://admin:hunter2@cam/x']}\n");
    let report = run(&mut engine);
    let text = format!("{:?}", (&report.applied, &report.pending_restart, &report.failed, &report.warnings));
    assert!(!text.contains("hunter2"), "{text}");
    assert_eq!(report.pending_restart, ["api.token", "streams.a"]);
}

#[test]
fn the_log_line_names_keys_and_is_one_line() {
    let report = ReloadReport {
        trigger: "api".into(),
        applied: (0..12).map(|i| format!("streams.s{i}")).collect(),
        pending_restart: vec!["api.listen".into()],
        failed: vec![oxrtc_api::ReloadFailure {
            component: "streams".into(),
            keys: vec!["streams.x".into()],
            error: "bad".into(),
        }],
        elapsed_ms: 3,
        ..ReloadReport::default()
    };
    let line = super::serve::line(&report);
    assert!(!line.contains('\n'));
    assert!(line.contains("+4 more") && line.contains("pending restart [api.listen]"), "{line}");
    assert!(line.contains("FAILED streams [streams.x]: bad") && line.ends_with("in 3 ms"), "{line}");
    let empty = super::serve::line(&ReloadReport::default());
    assert!(empty.contains("nothing changed"), "{empty}");
}

#[test]
fn a_file_replaced_by_something_that_is_not_a_file_is_refused_and_not_opened() {
    let f = File::new(&file(""));
    let mut engine = f.engine();
    // A directory stands for what cannot be told from here on every platform
    // (a FIFO with no writer, which `File::open` never returns from).
    std::fs::remove_file(&f.path).expect("remove");
    std::fs::create_dir(&f.path).expect("a directory in its place");
    let report = run(&mut engine);
    let _ = std::fs::remove_dir(&f.path);
    assert!(!report.ok);
    assert_eq!(report.failed[0].component, "load");
    assert!(report.failed[0].error.contains("not a regular file"), "{}", report.failed[0].error);
}
