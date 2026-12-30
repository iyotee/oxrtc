//! Scripted sources, fake backends and an HTTP helper for the API's tests.
#![allow(dead_code, missing_docs)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::collections::HashMap;
use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use base64::Engine;
use bytes::Bytes;
use oxrtc_api::{
    AnswerError, Answered, ApiState, Auth, IceRestart, ResourceError, SnapshotError, Snapshotter, WebRtcAnswerer,
};
use oxrtc_core::jpeg::Shape;
use oxrtc_core::{
    BoxFuture, CancellationToken, Codec, Declared, Drivers, FactoryCtx, Frame, Hub, Limits, MediaKind, ProducerSink,
    SourceDriver, SourceError, SourceFactory, SourceSpec, SpecError, Start, Stream, TrackInfo,
};
use tower::ServiceExt;

pub mod ws;

pub const USER: &str = "admin";
pub const PASS: &str = "api-s3cret";
pub const TOKEN: &str = "tok-abcdef";

pub const KEY: &[u8] = &[0, 0, 0, 2, 0x65, 0x88];
pub const DELTA: &[u8] = &[0, 0, 0, 2, 0x41, 0x9a];

#[derive(Clone)]
pub struct Script {
    pub declared: Option<Declared>,
    /// Empty: the source never announces tracks.
    pub tracks: Vec<TrackInfo>,
    pub tracks_after: Duration,
    /// Frames to publish, cycling over the tracks; video frames every 10th is a keyframe.
    pub frames: usize,
    pub interval: Duration,
    /// Every run fails at once with this error (an unreachable camera).
    pub fails_with: Option<String>,
    /// When not zero, each video frame is one NAL unit of this many bytes
    /// (a camera's picture), not [`KEY`] and [`DELTA`].
    pub video_bytes: usize,
    /// When not zero, each audio frame is this many bytes (of 0xd5), not 160.
    pub audio_bytes: usize,
    /// Published again just before the first frame: a camera whose
    /// parameter sets in band are not those of its description (the RTSP
    /// client publishes its track list again when it finds them).
    pub in_band: Option<Vec<TrackInfo>>,
    /// Published before frame `n`: a camera whose track list changes while
    /// it streams (a reconnection that brings its sound back). The frames
    /// still cycle over [`Script::tracks`].
    pub retrack: Option<(usize, Vec<TrackInfo>)>,
    /// A keyframe every this many frames of a track (10 by default).
    pub keyframe_every: usize,
    /// Before frame `n`, nothing for this long, its clock going on: a
    /// camera that stalled (its frames lost on the network), the frames
    /// after it that much later.
    pub stall: Option<(usize, Duration)>,
    /// What the source says of its connection (peer, protocol, counters).
    pub detail: Option<oxrtc_core::SourceDetail>,
}

impl Script {
    pub fn tracks(tracks: Vec<TrackInfo>, frames: usize) -> Self {
        Self {
            declared: None,
            tracks,
            tracks_after: Duration::ZERO,
            frames,
            interval: Duration::from_millis(20),
            fails_with: None,
            video_bytes: 0,
            audio_bytes: 0,
            in_band: None,
            retrack: None,
            keyframe_every: 10,
            stall: None,
            detail: None,
        }
    }

    pub fn video(codec: Codec, frames: usize) -> Self {
        Self::tracks(vec![TrackInfo::video(codec)], frames)
    }

    /// A source that declares `declared` and never produces anything.
    pub fn silent(declared: Declared) -> Self {
        Self { declared: Some(declared), ..Self::tracks(Vec::new(), 0) }
    }
}

struct FakeDriver(Script);

impl SourceDriver for FakeDriver {
    fn declared(&self) -> Option<Declared> {
        self.0.declared.clone()
    }

    fn detail(&self) -> Option<oxrtc_core::SourceDetail> {
        self.0.detail.clone()
    }

    fn run(
        self: Arc<Self>,
        sink: ProducerSink,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<(), SourceError>> {
        Box::pin(async move {
            let script = &self.0;
            if let Some(error) = &script.fails_with {
                return Err(SourceError::Unreachable(error.clone()));
            }
            if script.tracks.is_empty() {
                cancel.cancelled().await;
                return Ok(());
            }
            tokio::time::sleep(script.tracks_after).await;
            sink.set_tracks(script.tracks.clone()).map_err(|e| SourceError::Refused(e.to_string()))?;
            let mut stalled = 0i64;
            for n in 0..script.frames {
                tokio::time::sleep(script.interval).await;
                if let Some((at, pause)) = script.stall
                    && at == n
                {
                    tokio::time::sleep(pause).await;
                    stalled = i64::try_from(pause.as_millis()).unwrap_or(0) * 90;
                }
                if let (0, Some(in_band)) = (n, &script.in_band) {
                    sink.set_tracks(in_band.clone()).map_err(|e| SourceError::Refused(e.to_string()))?;
                }
                if let Some((at, tracks)) = &script.retrack
                    && *at == n
                {
                    sink.set_tracks(tracks.clone()).map_err(|e| SourceError::Refused(e.to_string()))?;
                }
                let track = n % script.tracks.len();
                let jpeg = script.tracks[track].codec == Codec::Jpeg;
                // Every Motion JPEG picture stands alone.
                let key = jpeg || (n / script.tracks.len()).is_multiple_of(script.keyframe_every.max(1));
                let data = match script.tracks[track].kind {
                    MediaKind::Video if jpeg => jpeg_picture(n as u64, script.video_bytes),
                    MediaKind::Video if script.video_bytes > 0 => picture(script.video_bytes, key, n as u64),
                    MediaKind::Video if key => Bytes::from_static(KEY),
                    MediaKind::Video => Bytes::from_static(DELTA),
                    MediaKind::Audio if script.audio_bytes > 0 => Bytes::from(vec![0xd5; script.audio_bytes]),
                    MediaKind::Audio => Bytes::from_static(&[0xd5; 160]),
                    MediaKind::Data => Bytes::from_static(&[0; 16]),
                };
                sink.publish(Frame::new(track as u8, n as i64 * 3600 + stalled, key, data))
                    .map_err(|e| SourceError::Refused(e.to_string()))?;
            }
            cancel.cancelled().await;
            Ok(())
        })
    }
}

/// A JPEG as a webcam sends one (`AVI1`, no Huffman tables: the decoder's
/// standard ones), its number `n` in its scan, `size` bytes of scan at least.
pub fn jpeg_picture(n: u64, size: usize) -> Bytes {
    let mut out = vec![0xff, 0xd8, 0xff, 0xe0, 0, 16, b'A', b'V', b'I', b'1', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    out.extend_from_slice(&[0xff, 0xdb, 0, 67, 0]);
    out.extend_from_slice(&[1; 64]);
    out.extend_from_slice(&[0xff, 0xc0, 0, 17, 8, 0, 48, 0, 64, 3, 1, 0x21, 0, 2, 0x11, 1, 3, 0x11, 1]);
    out.extend_from_slice(&[0xff, 0xda, 0, 12, 3, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0]);
    out.extend_from_slice(&n.to_be_bytes().map(|b| if b == 0xff { 0xfe } else { b }));
    out.resize(out.len().max(size), 0x5a);
    out.extend_from_slice(&[0xff, 0xd9]);
    out.into()
}

/// One length-prefixed NAL unit of `size` bytes, an IDR slice or not, the
/// frame's number `n` after its header (so that a test can tell frames apart).
fn picture(size: usize, key: bool, n: u64) -> Bytes {
    let size = size.max(9);
    let mut data = Vec::with_capacity(size + 4);
    data.extend_from_slice(&(size as u32).to_be_bytes());
    data.push(if key { 0x65 } else { 0x41 });
    data.extend_from_slice(&n.to_be_bytes());
    data.resize(size + 4, 0x5a);
    data.into()
}

/// Sources `fake:<key>` or `fake://user:pass@<key>`, scripted by key.
#[derive(Default)]
pub struct FakeFactory {
    scripts: Mutex<HashMap<String, Script>>,
}

impl FakeFactory {
    pub fn add(&self, key: &str, script: Script) {
        self.scripts.lock().unwrap().insert(key.to_owned(), script);
    }
}

impl SourceFactory for FakeFactory {
    fn schemes(&self) -> &[&'static str] {
        &["fake"]
    }

    fn build(&self, spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        let target = spec.target();
        let key = target.rsplit('@').next().unwrap_or(target).trim_start_matches('/');
        let key = key.split('/').next().unwrap_or(key);
        let script = self.scripts.lock().unwrap().get(key).cloned().ok_or(SpecError::Invalid("no such fake".into()))?;
        Ok(Arc::new(FakeDriver(script)))
    }
}

/// Sources of the named schemes whatever follows them: a quiet source with no
/// track, for a test that only needs the hub to accept the scheme (`rtsp:`
/// without a camera behind it).
pub struct AnyFactory(pub &'static [&'static str]);

impl SourceFactory for AnyFactory {
    fn schemes(&self) -> &[&'static str] {
        self.0
    }

    fn build(&self, _spec: &SourceSpec, _ctx: &FactoryCtx) -> Result<Arc<dyn SourceDriver>, SpecError> {
        Ok(Arc::new(FakeDriver(Script::tracks(Vec::new(), 0))))
    }
}

pub fn limits() -> Limits {
    Limits {
        idle_grace: Duration::from_millis(300),
        probe_timeout: Duration::from_secs(2),
        connect_timeout: Duration::from_secs(5),
        stall_timeout: Duration::from_secs(5),
        backoff_initial: Duration::from_millis(100),
        backoff_max: Duration::from_secs(1),
        ..Limits::default()
    }
}

pub fn hub(factory: Arc<FakeFactory>) -> Arc<Hub> {
    let mut drivers = Drivers::new();
    drivers.register(factory);
    Hub::new(drivers, limits())
}

pub fn auth() -> Auth {
    Auth::Credentials { basic: Some((USER.into(), PASS.into())), bearer: Some(TOKEN.into()) }
}

/// The profiler's own token, for an API built by [`profiled`].
pub const PROFILER_TOKEN: &str = "prof-tok-1234";

/// The metrics page's own token, for an API built by [`profiled`].
pub const METRICS_TOKEN: &str = "metrics-tok-5678";

/// A source with nothing to say: the page of the API's own numbers.
pub struct NoSource;

impl oxrtc_api::MetricsSource for NoSource {
    fn collect(&self, _out: &mut oxrtc_metrics::Builder) {}
    fn compat(&self, _sessions: bool) -> oxrtc_metrics::compat::Input {
        oxrtc_metrics::compat::Input::default()
    }
}

/// `s` with the metrics page on its own token, on the API's listener.
pub fn with_metrics_page(s: ApiState) -> ApiState {
    s.with_metrics(
        &oxrtc_api::config::MetricsSection { enabled: true, cache_ms: 0, ..Default::default() },
        Auth::Credentials { basic: None, bearer: Some(METRICS_TOKEN.into()) },
        false,
        Arc::new(NoSource),
    )
}

/// An ONVIF device that answers `200` to anything: the routes it serves are
/// outside the API's credential, and the pages' examples are answered by it.
#[derive(Debug)]
pub struct NullOnvif;

impl oxrtc_api::OnvifDevice for NullOnvif {
    fn handle(&self, _: oxrtc_api::OnvifRequest) -> oxrtc_api::OnvifResponse {
        oxrtc_api::OnvifResponse { status: 200, headers: Vec::new(), body: Bytes::from_static(b"ok") }
    }
}

/// An API with the profiler and the metrics page on, the profiler's longest
/// capture one second (a route answered with no `seconds` is a one-second
/// capture, not thirty).
pub fn profiled() -> Api {
    Api::build(|s| {
        with_metrics_page(s.with_onvif(Arc::new(NullOnvif)).with_profiling(
            Auth::Credentials { basic: None, bearer: Some(PROFILER_TOKEN.into()) },
            1,
            false,
            None,
            oxrtc_core::CancellationToken::new(),
        ))
    })
}

pub fn basic(user: &str, pass: &str) -> String {
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}")))
}

/// A fake answerer: records offers and answers with a scripted result.
pub struct FakeAnswerer {
    pub result: Result<String, AnswerError>,
    pub delay: Duration,
    pub seen: Mutex<Vec<(String, String, Option<SocketAddr>)>>,
    /// The `User-Agent` of each offer, in the same order.
    pub agents: Mutex<Vec<Option<String>>>,
    /// Each replacement of the ICE servers, as the API handed it over.
    pub ice: Mutex<Vec<Vec<oxrtc_api::config::IceServer>>>,
    /// The id of the session resource every answer names.
    pub resource: String,
    /// What a request on a resource other than `resource` is answered with,
    /// and on `resource` itself when it is `Err`.
    pub refusal: Mutex<Option<ResourceError>>,
    /// Each `PATCH` that reached the answerer: the resource and the body.
    pub patched: Mutex<Vec<(String, String)>>,
    /// What a `PATCH` that is taken answers: `Some` is an ICE restart.
    pub restart: Mutex<Option<IceRestart>>,
    /// Each `DELETE` that reached it.
    pub closed: Mutex<Vec<String>>,
    /// The reason the API gave for refusing the microphone of each offer
    /// (`api.allow_talk`), in the same order as `seen`.
    pub talk_offs: Mutex<Vec<Option<String>>>,
    /// What the next answers say of the offer's microphone line.
    pub mic: Mutex<Option<oxrtc_api::MicAnswer>>,
}

/// The resource id the fake answers name.
pub const RESOURCE: &str = "0123456789abcdef0123456789abcdef";

impl FakeAnswerer {
    pub fn new(result: Result<String, AnswerError>) -> Arc<Self> {
        Self::slow(result, Duration::ZERO)
    }
    pub fn slow(result: Result<String, AnswerError>, delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            result,
            delay,
            seen: Mutex::new(Vec::new()),
            agents: Mutex::new(Vec::new()),
            ice: Mutex::new(Vec::new()),
            resource: RESOURCE.into(),
            refusal: Mutex::new(None),
            patched: Mutex::new(Vec::new()),
            restart: Mutex::new(None),
            closed: Mutex::new(Vec::new()),
            talk_offs: Mutex::new(Vec::new()),
            mic: Mutex::new(None),
        })
    }

    /// What a request on `resource` is answered with.
    fn resource_result(&self, resource: &str) -> Result<(), ResourceError> {
        if let Some(refusal) = self.refusal.lock().unwrap().clone() {
            return Err(refusal);
        }
        if resource == self.resource { Ok(()) } else { Err(ResourceError::NotFound) }
    }
}

impl WebRtcAnswerer for FakeAnswerer {
    fn set_ice_servers(&self, servers: Vec<oxrtc_api::config::IceServer>) -> oxrtc_api::IceSummary {
        let turn = servers.iter().filter(|s| s.urls.iter().any(|u| u.starts_with("turn:"))).count();
        let stun = servers.iter().filter(|s| s.urls.iter().any(|u| u.starts_with("stun:"))).count();
        self.ice.lock().unwrap().push(servers);
        oxrtc_api::IceSummary { turn, stun }
    }

    fn answer(
        &self,
        stream: Arc<Stream>,
        offer_sdp: String,
        remote: Option<SocketAddr>,
        user_agent: Option<String>,
        talk_off: Option<String>,
    ) -> BoxFuture<'static, Result<Answered, AnswerError>> {
        self.seen.lock().unwrap().push((stream.name().to_owned(), offer_sdp, remote));
        self.agents.lock().unwrap().push(user_agent);
        self.talk_offs.lock().unwrap().push(talk_off);
        let mic = self.mic.lock().unwrap().clone();
        let result = self.result.clone();
        let delay = self.delay;
        let resource = self.resource.clone();
        Box::pin(async move {
            tokio::time::sleep(delay).await;
            result.map(|sdp| Answered { sdp, resource, mic })
        })
    }

    fn trickle(
        &self,
        resource: String,
        fragment: String,
    ) -> BoxFuture<'static, Result<Option<IceRestart>, ResourceError>> {
        self.patched.lock().unwrap().push((resource.clone(), fragment));
        let result = self.resource_result(&resource);
        let restart = self.restart.lock().unwrap().clone();
        Box::pin(async move { result.map(|()| restart) })
    }

    fn close(&self, resource: String) -> BoxFuture<'static, Result<(), ResourceError>> {
        self.closed.lock().unwrap().push(resource.clone());
        let result = self.resource_result(&resource);
        Box::pin(async move { result })
    }
}

pub struct FakeSnapshotter {
    pub result: Result<Bytes, SnapshotError>,
    pub delay: Duration,
    pub shapes: Mutex<Vec<Shape>>,
    /// The start of each picture asked, in order.
    pub starts: Mutex<Vec<Start>>,
}

impl FakeSnapshotter {
    pub fn new(result: Result<Bytes, SnapshotError>) -> Arc<Self> {
        Arc::new(Self { result, delay: Duration::ZERO, shapes: Mutex::new(Vec::new()), starts: Mutex::new(Vec::new()) })
    }
    pub fn slow(delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            result: Ok(Bytes::from_static(b"\xff\xd8")),
            delay,
            shapes: Mutex::new(Vec::new()),
            starts: Mutex::new(Vec::new()),
        })
    }
}

impl Snapshotter for FakeSnapshotter {
    fn jpeg(
        &self,
        _stream: Arc<Stream>,
        shape: Shape,
        start: Start,
    ) -> BoxFuture<'static, Result<Bytes, SnapshotError>> {
        self.shapes.lock().unwrap().push(shape);
        self.starts.lock().unwrap().push(start);
        let result = self.result.clone();
        let delay = self.delay;
        Box::pin(async move {
            tokio::time::sleep(delay).await;
            result
        })
    }
}

/// A test API: the router, the hub, and the scripted factory.
pub struct Api {
    pub router: Router,
    pub hub: Arc<Hub>,
    pub factory: Arc<FakeFactory>,
}

impl Api {
    pub fn new() -> Self {
        Self::build(|s| s)
    }

    pub fn build(configure: impl FnOnce(ApiState) -> ApiState) -> Self {
        Self::build_accepting(&[], configure)
    }

    /// [`Self::build`] with a hub that also accepts sources of `schemes`
    /// (see [`AnyFactory`]).
    pub fn build_accepting(schemes: &'static [&'static str], configure: impl FnOnce(ApiState) -> ApiState) -> Self {
        let factory = Arc::new(FakeFactory::default());
        let mut drivers = Drivers::new();
        drivers.register(factory.clone());
        if !schemes.is_empty() {
            drivers.register(Arc::new(AnyFactory(schemes)));
        }
        let hub = Hub::new(drivers, limits());
        let state = configure(ApiState::new(hub.clone(), "1.2.3-test", auth()));
        Self { router: oxrtc_api::router(state), hub, factory }
    }

    pub async fn send(&self, method: Method, uri: &str, body: Vec<u8>, authorization: Option<&str>) -> Reply {
        self.send_with(method, uri, body, authorization, &[]).await
    }

    /// [`Self::send`] with more headers.
    pub async fn send_with(
        &self,
        method: Method,
        uri: &str,
        body: Vec<u8>,
        authorization: Option<&str>,
        headers: &[(header::HeaderName, &[u8])],
    ) -> Reply {
        let mut request = Request::builder().method(method).uri(uri);
        if let Some(value) = authorization {
            request = request.header(header::AUTHORIZATION, value);
        }
        for (name, value) in headers {
            request = request.header(name, *value);
        }
        let request = request.body(Body::from(body)).unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        Reply { status, headers, body }
    }

    /// An authenticated call.
    pub async fn call(&self, method: Method, uri: &str) -> Reply {
        self.send(method, uri, Vec::new(), Some(&basic(USER, PASS))).await
    }
}

#[derive(Debug)]
pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Reply {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.text()))
    }
    pub fn content_type(&self) -> &str {
        self.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("")
    }
}

/// Every route of the API, with a method that reaches its handler.
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/api"),
    ("GET", "/api/paths/config"),
    ("POST", "/api/paths/config?name=x"),
    ("PATCH", "/api/paths/config?name=x"),
    ("PUT", "/api/paths/config?name=x"),
    ("DELETE", "/api/paths/config?name=x"),
    ("GET", "/api/paths/resolve?name=x"),
    ("GET", "/api/paths/table"),
    ("GET", "/api/paths/defaults"),
    ("PATCH", "/api/paths/defaults"),
    ("GET", "/api/schemes"),
    ("GET", "/api/openapi.yaml"),
    ("GET", "/api/schema.json"),
    ("GET", "/schema.json"),
    ("GET", "/api/stack"),
    ("GET", "/api/v1/diagnostics"),
    ("GET", "/api/streams"),
    ("PUT", "/api/streams?name=x&src=fake:x"),
    ("PATCH", "/api/streams?name=x&src=fake:x"),
    ("POST", "/api/streams?src=x&dst=y"),
    ("POST", "/api/ffmpeg?dst=x&file=y"),
    ("GET", "/api/talk"),
    ("DELETE", "/api/talk?dst=x"),
    ("GET", "/api/streams.dot"),
    ("GET", "/api/publish"),
    ("DELETE", "/api/publish?src=x&dst=y"),
    ("GET", "/api/config"),
    ("POST", "/api/config"),
    ("PATCH", "/api/config"),
    ("GET", "/api/log"),
    ("DELETE", "/api/log"),
    ("POST", "/api/restart"),
    ("POST", "/api/exit?code=0"),
    ("POST", "/api/reload"),
    ("GET", "/api/reload"),
    ("DELETE", "/api/streams?src=x"),
    ("GET", "/api/preload"),
    ("PUT", "/api/preload?src=x"),
    ("DELETE", "/api/preload?src=x"),
    ("POST", "/api/webrtc?src=x"),
    ("PUT", "/api/webrtc/ice"),
    ("GET", "/api/frame.jpeg?src=x"),
    ("GET", "/api/stream.mp4?src=x"),
    ("GET", "/api/stream.aac?src=x"),
    ("GET", "/api/stream.ts?src=x"),
    ("GET", "/api/frame.mp4?src=x"),
    ("GET", "/api/stream.mjpeg?src=x"),
    ("GET", "/api/stream.aac?src=x"),
    ("GET", "/api/stream.y4m?src=x"),
    ("GET", "/api/ws?src=x"),
    ("GET", "/api/recordings"),
    ("GET", "/api/recordings/segments?path=x"),
    ("GET", "/api/recordings/list?path=x"),
    ("GET", "/api/recordings/get?path=x"),
    ("GET", "/api/v1/info"),
    ("GET", "/api/v1/streams"),
    ("GET", "/api/v1/streams/x"),
    ("POST", "/api/v1/streams/x/restart"),
    ("POST", "/api/v1/streams/x/kick"),
    ("GET", "/api/v1/listeners"),
    ("GET", "/api/v1/limits"),
    ("GET", "/api/v1/config/streams"),
    ("GET", "/api/v1/config/streams/x"),
    ("PUT", "/api/v1/config/streams/x"),
    ("PATCH", "/api/v1/config/streams/x"),
    ("DELETE", "/api/v1/config/streams/x"),
    ("GET", "/api/v1/config/history"),
    ("POST", "/api/v1/config/rollback?to=1"),
    ("POST", "/api/v1/config/validate"),
    // The RTSPtoWeb routes (HASSHM1).
    ("GET", "/static"),
    ("GET", "/streams"),
    ("POST", "/stream/x/add"),
    ("POST", "/stream/x/edit"),
    ("GET", "/stream/x/delete"),
    ("POST", "/stream/x/delete"),
    ("DELETE", "/stream/x/delete"),
    ("GET", "/stream/x/reload"),
    ("GET", "/stream/x/info"),
    ("POST", "/stream/x/channel/0/add"),
    ("POST", "/stream/x/channel/0/edit"),
    ("GET", "/stream/x/channel/0/delete"),
    ("POST", "/stream/x/channel/0/delete"),
    ("DELETE", "/stream/x/channel/0/delete"),
    ("GET", "/stream/x/channel/0/reload"),
    ("GET", "/stream/x/channel/0/info"),
    ("GET", "/stream/x/channel/0/codec"),
    ("POST", "/stream/x/channel/0/webrtc"),
    // The older RTSPtoWebRTC server's routes, RTSPtoWeb's batch routes and its HLS addresses (HASSHM2).
    ("POST", "/stream"),
    ("POST", "/stream/receiver/x"),
    ("GET", "/stream/codec/x"),
    ("POST", "/streams/multi/control/add"),
    ("POST", "/streams/multi/control/delete"),
    ("GET", "/stream/x/channel/0/hls/live/index.m3u8"),
    ("GET", "/stream/x/channel/0/hlsll/live/index.m3u8"),
    ("GET", "/api/hooks"),
    ("GET", "/api/hooks/deliveries"),
    ("GET", "/api/hooks/catalog"),
    ("POST", "/api/hooks/test?endpoint=x"),
    ("POST", "/api/hooks/flush"),
    ("GET", "/api/ffmpeg"),
    ("GET", "/api/ffmpeg/devices"),
    ("GET", "/api/ffmpeg/hardware"),
    ("GET", "/api/ffmpeg/files"),
    // MediaMTX's WebRTC URL layout (F11 WHIPR3).
    ("POST", "/x/whip"),
    ("POST", "/x/whep"),
    ("OPTIONS", "/x/whip"),
    ("PATCH", "/x/whip/0123456789abcdef0123456789abcdef"),
    ("DELETE", "/x/whep/0123456789abcdef0123456789abcdef"),
    ("GET", "/x/publish"),
    ("GET", "/x/"),
    ("GET", "/x"),
    ("GET", "/no/such/route"),
];

/// Captures every log line written while the guard lives (current thread).
#[derive(Clone, Default)]
pub struct Logs(Arc<Mutex<Vec<u8>>>);

impl Logs {
    pub fn capture() -> (Self, tracing::subscriber::DefaultGuard) {
        let logs = Self::default();
        let writer = logs.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        // A second dispatcher, alive for the whole test binary. While this
        // capture is the only one registered, tracing asks the dispatcher of
        // whichever thread reaches a callsite first whether anyone wants it:
        // another test's thread, which has none, answers never, for every
        // thread and for good, and the line this capture waits for is not
        // written (`no_password_in_any_response_or_log` failed four runs in
        // five with eight test threads). With two registered, every
        // dispatcher is asked, this one included.
        static SECOND: OnceLock<tracing::Dispatch> = OnceLock::new();
        SECOND.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()));
        let guard = tracing::subscriber::set_default(subscriber);
        // A callsite another test thread registered before this capture
        // must not stay disabled for it (the same as oxrtc-core's channel
        // tests).
        tracing::callsite::rebuild_interest_cache();
        (logs, guard)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Polls `check` every 20 ms for up to `limit`.
pub async fn eventually(limit: Duration, mut check: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < deadline {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    check()
}

pub fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap()
}
