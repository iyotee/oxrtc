//! `hass:<name>` served from Home Assistant's own files, through a real hub:
//! the address of the file is a child source, built at each run, so a changed
//! file is followed by the next connection.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, ConsumerTag, Drivers, FactoryCtx, Frame, Hub, Limits, ProducerSink,
    SourceDriver, SourceError, SourceFactory, SourceSpec, SourceState, SpecError, Stream, TrackInfo, Want,
};
use oxrtc_hass::driver::HassFactory;
use oxrtc_hass::index::HassIndex;
use oxrtc_hass::pool::Pool;
use oxrtc_hass::settings::Settings;
use serde_json::{Value, json};

/// A camera that records the address it was run at, plays until told to end.
#[derive(Default)]
struct Seen {
    runs: Mutex<Vec<String>>,
    end_now: AtomicBool,
}

struct Camera {
    address: String,
    seen: Arc<Seen>,
}

impl SourceDriver for Camera {
    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            self.seen.runs.lock().unwrap().push(self.address.clone());
            sink.set_tracks(vec![TrackInfo::video(Codec::H264)]).unwrap();
            loop {
                if self.seen.end_now.swap(false, Ordering::SeqCst) {
                    return Err(SourceError::Unreachable("the camera server restarted".into()));
                }
                tokio::select! {
                    () = cancel.cancelled() => return Ok(()),
                    () = tokio::time::sleep(Duration::from_millis(20)) => {
                        let _ = sink.publish(Frame::new(0, 0, true, vec![0, 0, 0, 2, 0x65, 0x88].into()));
                    }
                }
            }
        })
    }
}

struct CameraFactory(Arc<Seen>);

impl SourceFactory for CameraFactory {
    fn schemes(&self) -> &[&'static str] {
        &["rtsp", "http"]
    }

    fn build(&self, spec: &SourceSpec, _: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        Ok(Arc::new(Camera { address: spec.expose().to_owned(), seen: self.0.clone() }))
    }
}

fn storage(dir: &Path, name: &str, array: &str, items: Value) {
    let text = json!({"version": 1, "minor_version": 1, "key": name, "data": {array: items}}).to_string();
    std::fs::create_dir_all(dir.join(".storage")).unwrap();
    std::fs::write(dir.join(".storage").join(name), text).unwrap();
}

/// Cameras: (entry id, entity id, title, stream_source).
fn home(dir: &Path, cameras: &[(&str, &str, &str, &str)]) {
    let entries: Vec<Value> = cameras
        .iter()
        .map(|(id, _, title, stream)| {
            json!({"entry_id": id, "domain": "generic", "title": title, "data": {}, "options": {"stream_source": stream}})
        })
        .collect();
    let entities: Vec<Value> = cameras
        .iter()
        .map(|(id, entity, ..)| json!({"entity_id": entity, "platform": "generic", "config_entry_id": id}))
        .collect();
    storage(dir, "core.config_entries", "entries", json!(entries));
    storage(dir, "core.entity_registry", "entities", json!(entities));
}

fn hub(dir: &Path, seen: &Arc<Seen>) -> Arc<Hub> {
    let index = HassIndex::open(Some(dir), &[("Manual".to_owned(), "rtsp://m:pw@10.1.1.1/man".to_owned())]).unwrap();
    let mut drivers = Drivers::new();
    drivers.register(Arc::new(CameraFactory(seen.clone())));
    drivers.register(Arc::new(HassFactory::new(Pool::new(Settings::default())).with_files(index)));
    Hub::new(
        drivers,
        Limits {
            idle_grace: Duration::from_millis(100),
            backoff_initial: Duration::from_millis(100),
            backoff_max: Duration::from_millis(200),
            ..Limits::default()
        },
    )
}

async fn watch(stream: &Arc<Stream>) -> tokio::task::JoinHandle<()> {
    let demanded = stream.clone();
    tokio::spawn(async move {
        let _sub = demanded.subscribe(&Want::all(), ConsumerTag::new("t")).await;
        std::future::pending::<()>().await;
    })
}

async fn until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn error_of(stream: &Arc<Stream>) -> String {
    let demand = watch(stream).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    let error = loop {
        match stream.snapshot().sources[0].state.clone() {
            SourceState::Retrying { error, .. } | SourceState::Failed { error } => break error,
            other => assert!(Instant::now() < deadline, "still {other:?}"),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    demand.abort();
    error
}

#[tokio::test]
async fn a_name_of_the_files_plays_the_address_they_hold_with_the_options_of_the_source() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), &[("e1", "camera.hall", "Hall", "rtsp://u:pw@10.0.0.1/a#transport=tcp")]);
    let seen = Arc::new(Seen::default());
    let hub = hub(dir.path(), &seen);
    let stream = hub.upsert("hall", &["hass:Hall#timeout=20#mode=hls"]).unwrap();
    let demand = watch(&stream).await;
    until("the camera ran", || !seen.runs.lock().unwrap().is_empty()).await;
    assert_eq!(seen.runs.lock().unwrap()[0], "rtsp://u:pw@10.0.0.1/a#transport=tcp#timeout=20");
    // What the stream lists never shows the address.
    let listed = format!("{:?}", stream.snapshot());
    assert!(!listed.contains("u:pw") && !listed.contains("10.0.0.1"), "{listed}");
    demand.abort();
}

#[tokio::test]
async fn a_changed_file_is_followed_by_the_next_connection_without_rebuilding_the_stream() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), &[("e1", "camera.hall", "Hall", "rtsp://10.0.0.1/first")]);
    let seen = Arc::new(Seen::default());
    let hub = hub(dir.path(), &seen);
    let stream = hub.upsert("hall", &["hass:camera.hall"]).unwrap();
    let demand = watch(&stream).await;
    until("the first run", || seen.runs.lock().unwrap().len() == 1).await;
    // Home Assistant's operator points the camera elsewhere, then the camera restarts.
    home(dir.path(), &[("e1", "camera.hall", "Hall", "rtsp://10.0.0.2/another-address")]);
    seen.end_now.store(true, Ordering::SeqCst);
    until("the second run", || seen.runs.lock().unwrap().len() >= 2).await;
    assert_eq!(seen.runs.lock().unwrap()[1], "rtsp://10.0.0.2/another-address");
    demand.abort();
}

#[tokio::test]
async fn a_deleted_file_keeps_the_last_address_for_the_next_connection() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), &[("e1", "camera.hall", "Hall", "rtsp://10.0.0.1/kept")]);
    let seen = Arc::new(Seen::default());
    let hub = hub(dir.path(), &seen);
    let stream = hub.upsert("hall", &["hass:Hall"]).unwrap();
    let demand = watch(&stream).await;
    until("the first run", || seen.runs.lock().unwrap().len() == 1).await;
    std::fs::remove_file(dir.path().join(".storage").join("core.entity_registry")).unwrap();
    seen.end_now.store(true, Ordering::SeqCst);
    until("the second run", || seen.runs.lock().unwrap().len() >= 2).await;
    assert_eq!(seen.runs.lock().unwrap()[1], "rtsp://10.0.0.1/kept");
    demand.abort();
}

#[tokio::test]
async fn an_ambiguous_title_is_declined_naming_both_and_an_unknown_name_offers_near_ones() {
    let dir = tempfile::tempdir().unwrap();
    home(
        dir.path(),
        &[("e1", "camera.a", "Hall", "rtsp://10.0.0.1/a"), ("e2", "camera.b", "Hall", "rtsp://10.0.0.2/b")],
    );
    let seen = Arc::new(Seen::default());
    let hub = hub(dir.path(), &seen);
    let error = error_of(&hub.upsert("hall", &["hass:Hall"]).unwrap()).await;
    assert!(error.contains("camera.a (Hall) and camera.b (Hall); use the entity id"), "{error}");
    let error = error_of(&hub.upsert("typo", &["hass:Hal"]).unwrap()).await;
    assert!(error.contains("no camera named") && error.contains("Hall"), "{error}");
    // The entity id is the way out.
    let stream = hub.upsert("fixed", &["hass:camera.b"]).unwrap();
    let demand = watch(&stream).await;
    until("the camera ran", || !seen.runs.lock().unwrap().is_empty()).await;
    assert_eq!(seen.runs.lock().unwrap()[0], "rtsp://10.0.0.2/b");
    demand.abort();
}

#[tokio::test]
async fn the_operator_s_table_is_searched_first_and_its_password_stays_out_of_every_message() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), &[]);
    let seen = Arc::new(Seen::default());
    let hub = hub(dir.path(), &seen);
    let stream = hub.upsert("man", &["hass:manual"]).unwrap();
    let demand = watch(&stream).await;
    until("the camera ran", || !seen.runs.lock().unwrap().is_empty()).await;
    assert_eq!(seen.runs.lock().unwrap()[0], "rtsp://m:pw@10.1.1.1/man");
    assert!(!format!("{:?}", stream.snapshot()).contains(":pw@"));
    demand.abort();
}

#[tokio::test]
async fn an_address_no_driver_serves_names_what_it_is_and_a_hass_address_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let entries = json!([
        {"entry_id": "e1", "domain": "generic", "title": "Door", "data": {}, "options": {"stream_source": "exec:true"}},
        {"entry_id": "e2", "domain": "generic", "title": "Loop", "data": {}, "options": {"stream_source": "hass:Loop"}},
    ]);
    let entities = json!([
        {"entity_id": "camera.door", "platform": "generic", "config_entry_id": "e1"},
        {"entity_id": "camera.loop", "platform": "generic", "config_entry_id": "e2"},
    ]);
    storage(dir.path(), "core.config_entries", "entries", entries);
    storage(dir.path(), "core.entity_registry", "entities", entities);
    let seen = Arc::new(Seen::default());
    let hub = hub(dir.path(), &seen);
    // No file can make a shell run: nothing serves exec:.
    let error = error_of(&hub.upsert("door", &["hass:Door"]).unwrap()).await;
    assert!(error.contains("exec: not served by this build"), "{error}");
    assert!(seen.runs.lock().unwrap().is_empty());
    let error = error_of(&hub.upsert("loop", &["hass:Loop"]).unwrap()).await;
    assert!(error.contains("cannot itself be a hass: source"), "{error}");
}

#[tokio::test]
async fn static_and_live_are_refused_where_they_cannot_apply() {
    let dir = tempfile::tempdir().unwrap();
    home(dir.path(), &[("e1", "camera.hall", "Hall", "rtsp://10.0.0.1/a")]);
    let seen = Arc::new(Seen::default());
    let hub = hub(dir.path(), &seen);
    assert!(hub.upsert("a", &["hass://ha.local:8123?entity_id=camera.x&token=t#static"]).is_err());
    // #live with no instance configured is the old refusal, naming the keys.
    let why = format!("{:?}", hub.upsert("b", &["hass:Hall#live"]).err().unwrap());
    assert!(why.contains("hass.url"), "{why}");
}
