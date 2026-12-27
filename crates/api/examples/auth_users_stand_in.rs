//! A server for looking at the web login of several principals in a browser
//! before the binary hands the engine to the API (F20H3): the real API router
//! and web interface on a real listener, behind a REAL `oxrtc-auth` engine
//! built from the users below. Three streams (`cam1`, `cam2`, `lobby`) wait
//! for a publisher, so the listing has names to show. `scripts/auth_login_proof.mjs`
//! drives it from headless Edge.
//!
//! `cargo run -p oxrtc-api --example auth_users_stand_in` prints
//! `listening 127.0.0.1:<port>` and serves until its input closes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic, clippy::print_stdout)]

use std::sync::Arc;

use oxrtc_api::{ApiState, Auth};
use oxrtc_auth::engine::Engine;
use oxrtc_core::{CancellationToken, Drivers, Hub, Limits};
use tokio::net::TcpListener;

/// The principals: a viewer of one stream, an operator of `cam*`, an
/// administrator, and a user with no permission at all.
const USERS: &str = "
auth:
  users:
    - {user: viewer, pass: viewpw, permissions: [{action: read, path: cam1}]}
    - {user: operator, pass: operatorpw, permissions: [{action: read, path: 'cam*'}, {action: streams, path: 'cam*'}]}
    - {user: admin, pass: adminpw, permissions: [{action: api}, {action: read}, {action: streams}, {action: config}]}
    - {user: nothing, pass: nopw}
";

#[tokio::main]
async fn main() {
    let built = oxrtc_auth::assemble::from_text(USERS, None).expect("the users");
    let engine = Engine::new(built.users, oxrtc_auth::Verifier::standard(), oxrtc_auth::Options::default());
    let hub = Hub::new(Drivers::new(), Limits::default());
    for name in ["cam1", "cam2", "lobby"] {
        hub.upsert(name, &[oxrtc_core::publisher::PUBLISHER_SPEC]).expect("a stream");
    }
    let state = ApiState::new(hub, "stand-in", Auth::users(Arc::new(engine)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    println!("listening {}", listener.local_addr().unwrap());
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        stop.cancel();
    });
    oxrtc_api::serve(listener, oxrtc_api::router(state), cancel).await.unwrap();
}
