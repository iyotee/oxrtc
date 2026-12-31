//! The file watcher against the built binary (F22RL2), on a real file written
//! the ways real editors and tools write it: each writer is followed by one
//! reload and no more, a half-written file is never parsed, a file that is
//! gone stops nothing, and a thousand rewrites in ten seconds are a few
//! reloads, not a thousand. `GET /api/reload?history` is the count.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;

/// The file as a test writes it: the ports, the watcher's timing, the streams.
fn text(ports: &Ports, interval: u64, streams: &[&str], comment: &str) -> String {
    let mut text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n  allow_reload: true\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         app:\n  watch_poll_ms: 100\n  watch_settle_ms: 200\n  reload_min_interval_ms: {interval}\n\
         streams:\n",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
    );
    for name in streams {
        text.push_str(&format!("  {name}: \"publisher:\"\n"));
    }
    text.push_str(comment);
    text
}

struct Run {
    dir: PathBuf,
    file: PathBuf,
    ports: Ports,
    interval: u64,
    child: Option<std::process::Child>,
}

impl Run {
    async fn start(tag: &str, interval: u64) -> Self {
        let dir = temp_dir(tag);
        let ports = Ports::free();
        let file = dir.join("oxrtc.yaml");
        std::fs::write(&file, text(&ports, interval, &["keep"], "")).unwrap();
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_oxrtc"))
            .args(["-c"])
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        wait_healthy(ports.api()).await;
        Self { dir, file, ports, interval, child: Some(child) }
    }

    fn api(&self) -> SocketAddr {
        self.ports.api()
    }

    /// The file's text with these streams and this trailing comment.
    fn text(&self, streams: &[&str], comment: &str) -> String {
        text(&self.ports, self.interval, streams, comment)
    }

    async fn get(&self, path: &str) -> serde_json::Value {
        let reply = Request::new("GET", path).auth(API_USER, API_PASS).send(self.api()).await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        reply.json()
    }

    async fn streams(&self) -> Vec<String> {
        let mut names: Vec<String> = self.get("/api/streams").await.as_object().unwrap().keys().cloned().collect();
        names.sort();
        names
    }

    /// The reports kept: how many the watcher started, and how many failed.
    async fn watched(&self) -> (usize, usize) {
        let history = self.get("/api/reload?history").await;
        let reports = history.as_array().unwrap();
        let watch = reports.iter().filter(|r| r["trigger"] == "watch").count();
        let failed = reports.iter().filter(|r| r["ok"] == false).count();
        (watch, failed)
    }

    /// Waits for `name` to be a stream (what the reload applied).
    async fn until_stream(&self, name: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.streams().await.contains(&name.to_owned()) {
            assert!(Instant::now() < deadline, "{name} never appeared: the watcher did not reload");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Waits until no further reload starts for a while, then counts them.
    async fn quiet(&self) -> (usize, usize) {
        tokio::time::sleep(Duration::from_millis(1_200)).await;
        self.watched().await
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn every_writer_a_file_meets_is_one_reload() {
    let run = Run::start("watch-writers", 0).await;
    assert_eq!(run.watched().await, (0, 0));
    let mut streams = vec!["keep"];
    let mut expected = 0;

    // `>`: truncate, then write.
    streams.push("by_redirect");
    std::fs::write(&run.file, run.text(&streams, "")).unwrap();
    run.until_stream("by_redirect").await;
    expected += 1;
    assert_eq!(run.quiet().await, (expected, 0), "a redirection");

    // Write beside, rename over: vim, VS Code's atomic save, `sed -i`.
    streams.push("by_rename");
    let beside = run.dir.join("oxrtc.yaml.new");
    std::fs::write(&beside, run.text(&streams, "")).unwrap();
    std::fs::rename(&beside, &run.file).unwrap();
    run.until_stream("by_rename").await;
    expected += 1;
    assert_eq!(run.quiet().await, (expected, 0), "a rename over the file");

    // `cp`.
    streams.push("by_copy");
    let source = run.dir.join("copied-from.yaml");
    std::fs::write(&source, run.text(&streams, "")).unwrap();
    std::fs::copy(&source, &run.file).unwrap();
    run.until_stream("by_copy").await;
    expected += 1;
    assert_eq!(run.quiet().await, (expected, 0), "a copy");

    // `touch` only: the bytes are the same.
    let file = std::fs::OpenOptions::new().write(true).open(&run.file).unwrap();
    file.set_modified(std::time::SystemTime::now() + Duration::from_secs(60)).unwrap();
    drop(file);
    assert_eq!(run.quiet().await, (expected, 0), "a touch is no reload");

    // Delete, then create: the gap reloads nothing and stops nothing.
    std::fs::remove_file(&run.file).unwrap();
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(run.watched().await, (expected, 0), "a vanished file is not a reload");
    assert!(run.streams().await.contains(&"by_copy".to_owned()), "and the server keeps what it has");
    streams.push("by_recreate");
    std::fs::write(&run.file, run.text(&streams, "")).unwrap();
    run.until_stream("by_recreate").await;
    expected += 1;
    assert_eq!(run.quiet().await, (expected, 0), "a file that is back");

    // Gone for 3 s and put back as it was: nothing to load.
    let kept = std::fs::read(&run.file).unwrap();
    std::fs::remove_file(&run.file).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    std::fs::write(&run.file, kept).unwrap();
    assert_eq!(run.quiet().await, (expected, 0), "the same bytes are no reload");
}

#[tokio::test]
async fn a_writer_that_dribbles_is_read_once_when_it_is_done() {
    let run = Run::start("watch-dribble", 0).await;
    let wanted = run.text(&["keep", "dribbled"], "# dribbled in, one byte at a time\n");
    let started = Instant::now();
    {
        let mut file = std::fs::File::create(&run.file).unwrap();
        for byte in wanted.as_bytes() {
            file.write_all(&[*byte]).unwrap();
            file.flush().unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let wrote = started.elapsed();
    run.until_stream("dribbled").await;
    // A byte every 10 ms: the file is a long time half written (the whole
    // text is hundreds of bytes), and never parsed in that state.
    assert!(wrote > Duration::from_secs(2), "the writer was slow: {wrote:?}");
    assert_eq!(run.quiet().await, (1, 0), "one reload, of the whole file");
}

#[tokio::test]
async fn a_thousand_rewrites_in_ten_seconds_are_a_few_reloads() {
    let run = Run::start("watch-storm", 1_000).await;
    let started = Instant::now();
    for n in 0..1_000u32 {
        let streams = if n % 2 == 0 { vec!["keep"] } else { vec!["keep", "flicker"] };
        std::fs::write(&run.file, run.text(&streams, &format!("# rewrite {n}\n"))).unwrap();
        let due = started + Duration::from_millis(u64::from(n + 1) * 10);
        tokio::time::sleep(due.saturating_duration_since(Instant::now())).await;
    }
    let stormed = started.elapsed();
    // The last write names a stream no earlier one had.
    std::fs::write(&run.file, run.text(&["keep", "final"], "# done\n")).unwrap();
    run.until_stream("final").await;
    let (reloads, failed) = run.quiet().await;
    // A writer that never stops is waited for 10 s, then the file is read once as it is
    // (`app.watch_settle_ms`): that read alone may find it half written, and is refused.
    let as_it_was = usize::try_from(stormed.as_secs() / 10).unwrap();
    assert!(failed <= as_it_was, "{failed} half-written files parsed in a storm of {stormed:?}");
    assert!((1..=4).contains(&reloads), "{reloads} reloads for 1000 writes");
}

#[tokio::test]
async fn a_large_file_is_read_whole() {
    let run = Run::start("watch-large", 0).await;
    let comment = "# padding padding padding padding padding padding padding padding padding\n".repeat(13_000);
    assert!(comment.len() > 900 * 1024);
    std::fs::write(&run.file, run.text(&["keep", "large"], &comment)).unwrap();
    run.until_stream("large").await;
    assert_eq!(run.quiet().await, (1, 0));
}

#[tokio::test]
async fn a_bad_save_is_one_report_and_the_next_good_one_is_applied() {
    let run = Run::start("watch-bad", 0).await;
    std::fs::write(&run.file, "api: [unclosed\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while run.watched().await.1 == 0 {
        assert!(Instant::now() < deadline, "the bad file was never reported");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // The same bad bytes are not reported at every look.
    assert_eq!(run.quiet().await, (1, 1));
    assert_eq!(run.streams().await, ["keep"], "the server went on as it was");
    std::fs::write(&run.file, run.text(&["keep", "after_bad"], "")).unwrap();
    run.until_stream("after_bad").await;
    assert_eq!(run.quiet().await, (2, 1));
}

#[tokio::test]
async fn watch_false_in_the_file_stops_the_watcher_and_the_route_still_works() {
    let run = Run::start("watch-off", 0).await;
    let off = run.text(&["keep", "first"], "").replace("watch_poll_ms: 100", "watch: false\n  watch_poll_ms: 100");
    std::fs::write(&run.file, off).unwrap();
    // The watcher sees this one (it is on), applies it, and is off after it.
    run.until_stream("first").await;
    let on =
        run.text(&["keep", "first", "second"], "").replace("watch_poll_ms: 100", "watch: false\n  watch_poll_ms: 100");
    std::fs::write(&run.file, on).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!run.streams().await.contains(&"second".to_owned()), "a watcher that is off reads nothing");
    let reply = Request::new("POST", "/api/reload").auth(API_USER, API_PASS).send(run.api()).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert!(run.streams().await.contains(&"second".to_owned()), "POST /api/reload alone works");
}
