//! A real FFmpeg RTSP reader that counts what it receives, shared by the
//! tests that prove a change of the running server leaves its readers alone.
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use super::Tools;

/// A real FFmpeg RTSP reader counting the frames it receives (`-progress`).
pub struct Reader {
    /// Held so that the reader dies with the test (`kill_on_drop`).
    _child: Child,
    seen: Arc<Mutex<Seen>>,
}

#[derive(Default)]
struct Seen {
    /// Progress reports in which the frame count or the media time moved.
    frames: u64,
    count: u64,
    media_us: i64,
    /// The first progress lines, for a failure message.
    raw: String,
    last_advance: Option<Instant>,
    longest_stall: Duration,
    /// What FFmpeg said on its error output (a reader that never gets a frame says why).
    said: String,
}

impl Reader {
    pub fn start(tools: &Tools, url: &str) -> Self {
        let mut child = Command::new(&tools.ffmpeg)
            .args(["-hide_banner", "-loglevel", "warning", "-nostats", "-rtsp_transport", "tcp", "-i", url])
            .args(["-map", "0:v:0", "-c", "copy", "-f", "null", "-"])
            .args(["-progress", "pipe:1", "-stats_period", "0.2"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let said = seen.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut seen = said.lock().unwrap();
                if seen.said.len() < 4096 {
                    seen.said.push_str(&line);
                    seen.said.push('\n');
                }
            }
        });
        let sink = seen.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut seen = sink.lock().unwrap();
                // The frame counter of a stream copy is not the same on every
                // FFmpeg release (the CI's Ubuntu 24.04 has 6.1, and a reader
                // there showed no frame in 60 s): the media time written
                // (`out_time_us`) is what moves on all of them.
                if seen.raw.len() < 600 {
                    seen.raw.push_str(&line);
                    seen.raw.push(' ');
                }
                let moved = if let Some(count) = line.strip_prefix("frame=").and_then(|n| n.trim().parse::<u64>().ok())
                {
                    let moved = count > seen.count;
                    seen.count = seen.count.max(count);
                    moved
                } else if let Some(us) = line.strip_prefix("out_time_us=").and_then(|n| n.trim().parse::<i64>().ok()) {
                    let moved = us > seen.media_us;
                    seen.media_us = seen.media_us.max(us);
                    moved
                } else {
                    false
                };
                if moved {
                    let now = Instant::now();
                    if let Some(before) = seen.last_advance {
                        seen.longest_stall = seen.longest_stall.max(now - before);
                    }
                    seen.frames += 1;
                    seen.last_advance = Some(now);
                }
            }
        });
        Self { _child: child, seen }
    }

    pub fn frames(&self) -> u64 {
        self.seen.lock().unwrap().frames
    }

    pub fn stall(&self) -> Duration {
        self.seen.lock().unwrap().longest_stall
    }

    pub async fn advances(&self, what: &str) {
        self.advances_within(what, Duration::from_secs(8)).await;
    }

    /// The first frames of a cold camera wait for the camera's first
    /// keyframe, and a CI runner takes longer than a developer's machine to
    /// start FFmpeg twice (the camera's and the reader's): a longer deadline
    /// there, the short one once everything flows.
    pub async fn advances_within(&self, what: &str, within: Duration) {
        let before = self.frames();
        let deadline = Instant::now() + within;
        while self.frames() < before + 10 {
            if Instant::now() >= deadline {
                let seen = self.seen.lock().unwrap();
                panic!(
                    "{what}: the reader stopped at report {before}; FFmpeg said: {}; its first progress: {}",
                    seen.said, seen.raw
                );
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}
