//! Endless publishers against the binary (WHIPQ3): publish and stop, again and
//! again with a viewer attached, then one publisher for a long time; the
//! server's memory, handles and threads must not grow. Ignored: run it with
//! `--ignored`; `OXRTC_WHIP_SOAK_CYCLES` (2000) and `OXRTC_WHIP_SOAK_SECONDS`
//! (1800) set its length.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
#[path = "../../../crates/webrtc/tests/common/publisher.rs"]
#[allow(dead_code, clippy::all, clippy::pedantic)]
mod publisher;
mod whip_kit;

use std::time::{Duration, Instant};

use common::launch::{API_PASS, API_USER};
use common::whep::play_as;
use publisher::Unit;
use whip_kit::{STREAM, Server, gop};

/// What the server process holds now.
#[derive(Debug, Clone, Copy)]
struct Held {
    memory: u64,
    handles: u64,
    threads: u64,
}

#[cfg(windows)]
fn held(pid: u32) -> Held {
    let script = format!("$p = Get-Process -Id {pid}; \"$($p.WorkingSet64) $($p.HandleCount) $($p.Threads.Count)\"");
    let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &script]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut figures = text.split_whitespace().map(|f| f.parse().unwrap());
    let mut next = || figures.next().unwrap_or_else(|| panic!("no figures for {pid}: {text}"));
    Held { memory: next(), handles: next(), threads: next() }
}

#[cfg(not(windows))]
fn held(pid: u32) -> Held {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let figure = |key: &str| -> u64 {
        let line = status.lines().find(|line| line.starts_with(key)).unwrap();
        line.split_whitespace().nth(1).unwrap().parse().unwrap()
    };
    let handles = std::fs::read_dir(format!("/proc/{pid}/fd")).unwrap().count() as u64;
    Held { memory: figure("VmRSS:") * 1024, handles, threads: figure("Threads:") }
}

fn length(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(default)
}

/// At most 5 percent over `first`, with a floor for the small figures.
fn within(what: &str, first: u64, now: u64, floor: u64) {
    let allowed = first + (first / 20).max(floor);
    assert!(now <= allowed, "{what} grew from {first} to {now} (allowed {allowed})");
}

fn stayed(first: Held, now: Held) {
    within("memory", first.memory, now.memory, 8 * 1024 * 1024);
    within("handles", first.handles, now.handles, 16);
    within("threads", first.threads, now.threads, 4);
}

/// About 5 Mbit/s: 25 kB pictures.
fn five_megabits(first: u64) -> Vec<Unit> {
    gop(first)
        .into_iter()
        .map(|mut unit| {
            unit.data.extend(std::iter::repeat_n(0x55, 24_500));
            unit
        })
        .collect()
}

#[tokio::test]
#[ignore = "a soak of half an hour and more"]
async fn publishers_that_come_and_go_and_one_that_stays_leave_the_server_as_it_was() {
    let cycles = length("OXRTC_WHIP_SOAK_CYCLES", 2000);
    let seconds = length("OXRTC_WHIP_SOAK_SECONDS", 1800);
    let server = Server::start().await;
    let pid = server.oxrtc.child.id().unwrap();
    let auth = (API_USER, API_PASS);
    let mut warm = None;
    for n in 0..cycles {
        let camera = server.publish().await.unwrap_or_else(|reply| panic!("cycle {n}: {}", reply.text()));
        camera.peer.try_send(gop(0)).await;
        // Every tenth publisher is watched.
        if n % 10 == 0 {
            let played = play_as(server.api, auth, STREAM, None, false, 5, Duration::from_secs(10)).await;
            assert!(played.video_frames >= 5, "cycle {n}: {} pictures", played.video_frames);
        }
        let gone = server.send("DELETE", &camera.location, None).await;
        assert_eq!(gone.status, 200, "cycle {n}: {}", gone.text());
        camera.peer.hang_up().await;
        // The first hundred fill the pools: the figures after them are the measure.
        if n == 99.min(cycles - 1) {
            warm = Some(held(pid));
        }
        if n % 100 == 99 {
            eprintln!("cycle {}: {:?}", n + 1, held(pid));
        }
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    let after = held(pid);
    let warm = warm.unwrap();
    eprintln!("cycles: warm {warm:?}, after {after:?}");
    stayed(warm, after);

    let camera = server.publish().await.unwrap_or_else(|reply| panic!("{}", reply.text()));
    let started = Instant::now();
    let mut first_minute = None;
    let mut picture = 0;
    let mut sampled = Instant::now();
    while started.elapsed() < Duration::from_secs(seconds) {
        camera.peer.try_send(five_megabits(picture)).await;
        picture += 25;
        tokio::time::sleep(Duration::from_secs(1)).await;
        if sampled.elapsed() >= Duration::from_secs(60.min(seconds / 2)) {
            sampled = Instant::now();
            let now = held(pid);
            eprintln!("after {:?}: {now:?}", started.elapsed());
            first_minute.get_or_insert(now);
        }
    }
    let end = held(pid);
    let first_minute = first_minute.unwrap_or(end);
    eprintln!("long publisher: first {first_minute:?}, end {end:?}");
    stayed(first_minute, end);
    server.stop().await;
}
