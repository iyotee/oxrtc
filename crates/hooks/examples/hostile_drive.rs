//! The engine alone under an event storm, for `bench/hooks/storm.py` (F23
//! HKD3): one JSON line every few seconds on stdout (queues and counters), the
//! log on stderr, then a timed shutdown. Endpoints keep the default limits.
//!
//! `cargo run --release -p oxrtc-hooks --example hostile_drive --
//! --seconds 300 --rate 2000 --report 5 --endpoint name=http://127.0.0.1:1/x`
//!
//! `HOOK_SECRET` and `HOOK_HEADER`, when set, sign every delivery and go out as
//! its `Authorization` header: the driver searches every output for both.
#![allow(clippy::print_stdout, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use oxrtc_hooks::config::{Endpoint, RawEndpoint};
use oxrtc_hooks::engine::Engine;
use oxrtc_hooks::kind::EventKind;
use oxrtc_hooks::section::HooksConfig;
use oxrtc_hooks::stats::{DropReason, Outcome};
use oxrtc_hooks::transport::CallerTransport;
use serde_json::{Map, Value, json};

struct Args {
    seconds: u64,
    rate: u64,
    report: u64,
    endpoints: Vec<(String, String)>,
}

fn args() -> Args {
    let mut out = Args { seconds: 30, rate: 2000, report: 5, endpoints: Vec::new() };
    let mut given = std::env::args().skip(1);
    while let Some(flag) = given.next() {
        let value = given.next().expect("every flag takes a value");
        match flag.as_str() {
            "--seconds" => out.seconds = value.parse().expect("seconds"),
            "--rate" => out.rate = value.parse().expect("rate"),
            "--report" => out.report = value.parse().expect("report"),
            "--endpoint" => {
                let (name, url) = value.split_once('=').expect("name=url");
                out.endpoints.push((name.to_owned(), url.to_owned()));
            }
            other => panic!("unknown flag {other}"),
        }
    }
    out
}

fn report(engine: &Engine) -> Value {
    let mut endpoints = Map::new();
    for e in engine.status() {
        let s = e.snapshot;
        let drops: Map<String, Value> =
            DropReason::ALL.iter().zip(s.drops).map(|(r, n)| (r.name().to_owned(), json!(n))).collect();
        let mut one = Map::new();
        for (outcome, count) in Outcome::ALL.iter().zip(s.outcomes) {
            one.insert(outcome.name().to_owned(), json!(count));
        }
        one.insert("events".into(), json!(s.events));
        one.insert("queued".into(), json!(s.queue_depth));
        one.insert("in_flight".into(), json!(s.in_flight));
        one.insert("suspect".into(), json!(s.suspect));
        one.insert("drops".into(), Value::Object(drops));
        endpoints.insert(e.name, Value::Object(one));
    }
    Value::Object(endpoints)
}

fn main() {
    let args = args();
    tracing_subscriber::fmt().with_ansi(false).with_writer(std::io::stderr).init();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    runtime.block_on(run(args));
}

async fn run(args: Args) {
    let has = |name: &str| std::env::var_os(name).is_some();
    let endpoints: Vec<Endpoint> = args
        .endpoints
        .iter()
        .map(|(name, url)| {
            let mut raw = RawEndpoint { url: Some(url.clone()), ..RawEndpoint::default() };
            if has("HOOK_SECRET") {
                raw.secret_env = Some("HOOK_SECRET".into());
            }
            if has("HOOK_HEADER") {
                raw.headers_env = vec![("Authorization".into(), "HOOK_HEADER".into())];
            }
            Endpoint::build(name, raw).unwrap()
        })
        .collect();
    let config = HooksConfig { endpoints, ..HooksConfig::default() };
    let env = config.resolve_env(&|name| std::env::var(name).ok()).unwrap();
    let transport = Arc::new(CallerTransport::build(&config.endpoints, "oxrtc-storm").unwrap());
    let engine = Engine::start(&config, env, transport, env!("CARGO_PKG_VERSION")).unwrap();

    let started = Instant::now();
    let length = Duration::from_secs(args.seconds);
    let mut tick = tokio::time::interval(Duration::from_millis(10));
    let (mut emitted, mut slowest, mut next_report) = (0_u64, Duration::ZERO, Duration::from_secs(args.report));
    // One slow call on a busy machine is its scheduler; many are the engine.
    let mut over_1ms = 0_u64;
    while started.elapsed() < length {
        tick.tick().await;
        // As many as the clock owes: a late tick is made up, not lost.
        let due = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX).saturating_mul(args.rate) / 1000;
        while emitted < due {
            let kind = if emitted % 2 == 0 { EventKind::ReaderStarted } else { EventKind::ReaderStopped };
            let data = json!({"reader_type": "rtspSession", "reader_id": emitted});
            let before = Instant::now();
            engine.emit_kind(kind, Some(&format!("cam{}", emitted % 16)), data);
            let took = before.elapsed();
            slowest = slowest.max(took);
            over_1ms += u64::from(took > Duration::from_millis(1));
            emitted += 1;
        }
        if started.elapsed() >= next_report {
            next_report += Duration::from_secs(args.report);
            let line = json!({"t": started.elapsed().as_secs_f64(), "emitted": emitted,
                "emit_max_us": slowest.as_micros(), "endpoints": report(&engine)});
            println!("{line}");
        }
    }
    let stopping = Instant::now();
    let dropped = engine.shutdown(Duration::from_millis(u64::from(config.shutdown_flush_ms))).await;
    // What `GET /api/hooks` and `/deliveries` are built from.
    let ring = format!("{:?}{:?}", engine.deliveries(None, 200), engine.status());
    let line = json!({"final": true, "emitted": emitted, "emit_max_us": slowest.as_micros(),
        "emit_over_1ms": over_1ms, "shutdown_ms": stopping.elapsed().as_millis(), "dropped": dropped,
        "endpoints": report(&engine), "api": ring});
    println!("{line}");
}
