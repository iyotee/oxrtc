//! The pulled WebRTC sources on the binary's own drivers (F29 WH1, D103):
//! every `webrtc:` spelling of go2rtc's README and MediaMTX's `whep://` are
//! read from a configuration file as they are written, the vendor formats
//! whose dialect is not built name their step, and a source that runs says
//! what is missing instead of playing nothing.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::time::Duration;

use oxrtc::App;
use oxrtc_api::config::parse;
use oxrtc_core::{ConsumerTag, HubError, SourceState, SpecError, Want};

async fn start(streams: &str) -> App {
    let rtsp_port = common::free_tcp_port();
    let text = format!(
        "api:\n  listen: 127.0.0.1:0\n  username: a\n  password: b\nrtsp:\n  listen: 127.0.0.1:{rtsp_port}\n\
         webrtc:\n  listen: 127.0.0.1:0\nstreams:\n{streams}"
    );
    let (config, warnings) = parse(&text).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    App::start(&config, None).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_spellings_of_go2rtcs_readme_and_mediamtxs_are_read_as_written() {
    // internal/webrtc/README.md of go2rtc, the two that need no vendor, and
    // MediaMTX's, as a configuration file carries them.
    let app = start(
        "  webrtc-go2rtc: webrtc:ws://192.168.1.123:1984/api/ws?src=camera1\n\
         \x20 webrtc-whep: webrtc:http://192.168.1.123:1984/api/webrtc?src=camera1\n\
         \x20 mediamtx: whep://192.168.1.123:8889/camera1/whep\n\
         \x20 mediamtx-tls: wheps://mtx.example.net/camera1/whep\n",
    )
    .await;
    for name in ["webrtc-go2rtc", "webrtc-whep", "mediamtx", "mediamtx-tls"] {
        assert!(app.hub().get(name).is_some(), "{name} was refused");
    }
    let schemes = app.hub().schemes();
    for scheme in ["webrtc", "whep", "wheps"] {
        assert!(schemes.iter().any(|s| s == scheme), "{scheme} is not in {schemes:?}");
    }
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_vendor_formats_of_the_readme_not_built_yet_name_the_step_that_brings_them() {
    let app = start("  keep: webrtc:http://192.168.1.123:1984/api/webrtc?src=camera1\n").await;
    for (source, step) in [
        ("webrtc:http://192.168.1.123:8000/call/webrtc_local#format=creality", "WH3"),
        ("webrtc:ws://192.168.1.123/webrtc_ws#format=openipc#ice_servers=[{\"urls\":\"stun:s\"}]", "WS5"),
        ("webrtc:wss://x.amazonaws.com/?a=b#format=switchbot#resolution=hd#play_type=0#client_id=c", "WS5"),
        ("webrtc:http://192.168.1.123:5000/signaling/camera1?kvs#format=wyze", "WS6"),
    ] {
        match app.hub().upsert("vendor", &[source]) {
            Err(HubError::Spec { error: SpecError::Unsupported(reason), .. }) => {
                assert!(reason.contains(step), "{source}: {reason}");
            }
            other => panic!("{source}: {:?}", other.map(|_| ())),
        }
    }
    assert!(app.hub().get("vendor").is_none(), "a refused source made no stream");
    // Kinesis is built (F29 WS3): the README's own example is read, and made into a stream that dials when it is watched.
    let kinesis = "webrtc:wss://x.amazonaws.com/?a=b#format=kinesis#client_id=c#ice_servers=[{\"urls\":\"stun:s\"}]";
    assert!(app.hub().upsert("kinesis", &[kinesis]).is_ok());
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pulled_source_whose_server_is_not_there_is_unreachable_and_hides_its_token() {
    // The WebSocket dialect is built (F29 WS2): nothing listens on port 9, so the run fails on the
    // connection, in the class every source that cannot be reached has.
    let app = start("  pulled: webrtc:ws://127.0.0.1:9/api/ws?src=camera1#token=secret-bearer\n").await;
    let stream = app.hub().get("pulled").unwrap();
    let _ =
        tokio::time::timeout(Duration::from_secs(10), stream.subscribe(&Want::all(), ConsumerTag::new("test"))).await;
    let source = stream.snapshot().sources[0].clone();
    let error = match &source.state {
        SourceState::Failed { error } | SourceState::Retrying { error, .. } => error.clone(),
        other => source.last_error.clone().unwrap_or_else(|| format!("{other:?}")),
    };
    assert!(error.starts_with("unreachable:"), "{error}");
    assert!(!format!("{source:?}").contains("secret-bearer"), "the token is never listed");
    assert!(app.shutdown().await);
}
