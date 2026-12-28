//! The signature, checked by the reference library of the Standard Webhooks
//! specification (Python's `standardwebhooks`) over a real socket, including a
//! rotation (two secrets: the receiver knows only the second).
//!
//! Needs a Python with `standardwebhooks` installed: `python -m venv v; v/Scripts/python
//! -m pip install standardwebhooks`, then
//! `SWH_PYTHON=v/Scripts/python cargo test -p oxrtc-hooks --test standardwebhooks -- --ignored`.
//! The test is ignored because no CI job has such an interpreter (a test that
//! skipped itself would turn a job green for nothing); the run that proves a
//! release does it by hand.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use oxrtc_hooks::config::{Endpoint, RawEndpoint};
use oxrtc_hooks::engine::Engine;
use oxrtc_hooks::kind::EventKind;
use oxrtc_hooks::section::HooksConfig;
use oxrtc_hooks::transport::CallerTransport;
use serde_json::json;

const CURRENT: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
const NEXT: &str = "whsec_C2FVsBQIhrscChlQIMV+b5sSYspob7oD";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs Python with standardwebhooks: set SWH_PYTHON"]
async fn the_reference_library_verifies_every_delivery_including_a_rotation() {
    let python = std::env::var("SWH_PYTHON").expect("SWH_PYTHON names a Python with standardwebhooks");
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/swh_receiver.py");
    let mut child = Command::new(python)
        .args(["-I", script, NEXT, "4"])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("python starts");
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let port: u16 = lines.next().unwrap().unwrap().trim().parse().unwrap();

    let raw = RawEndpoint {
        url: Some(format!("http://127.0.0.1:{port}/hook")),
        secret_env: Some("CURRENT".into()),
        secret_env_next: Some("NEXT".into()),
        ..RawEndpoint::default()
    };
    let config = HooksConfig { endpoints: vec![Endpoint::build("py", raw).unwrap()], ..HooksConfig::default() };
    let env = config
        .resolve_env(&|name| match name {
            "CURRENT" => Some(CURRENT.to_owned()),
            "NEXT" => Some(NEXT.to_owned()),
            _ => None,
        })
        .unwrap();
    let transport = Arc::new(CallerTransport::build(&config.endpoints, "oxrtc-test").unwrap());
    let engine = Engine::start(&config, env, transport, "9.9.9").unwrap();
    let mut sent = Vec::new();
    for n in 0..4 {
        let event =
            engine.make(EventKind::ReaderStarted, Some(&format!("cam{n}")), json!({"reader_type": "rtspSession"}));
        sent.push(event.id.clone());
        engine.emit(event);
    }
    let done = tokio::task::spawn_blocking(move || {
        let verdict = lines.next().unwrap().unwrap();
        let ids = lines.next().unwrap().unwrap();
        (verdict, ids)
    });
    let (verdict, ids) =
        tokio::time::timeout(Duration::from_secs(30), done).await.expect("the receiver finished").unwrap();
    let _ = child.wait();
    assert_eq!(verdict, "VERIFIED 4 REJECTED 0", "{verdict}");
    let mut got: Vec<&str> = ids.trim_start_matches("IDS ").split(' ').collect();
    got.sort_unstable();
    sent.sort();
    assert_eq!(got, sent);
}
