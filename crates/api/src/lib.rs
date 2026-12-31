//! Configuration loader and HTTP API of oxrtc.
//!
//! The API is the go2rtc-compatible surface openIVR uses (see
//! `docs/COMPATIBILITY.md`), on axum. It does not depend on the WebRTC or
//! FFmpeg crates: it reaches them through [`WebRtcAnswerer`] and
//! [`Snapshotter`], which the binary implements.
//!
//! `GET /api/ws` is go2rtc's WebSocket API ([`ws`]): the same WebRTC
//! sessions, signalled over a socket, and MSE (fragmented MP4 from
//! `oxrtc-mp4`) written over it. `GET /api/stream.mp4` and
//! `GET /api/frame.mp4` write the same fragmented MP4 as an HTTP body.
//!
//! Every route is authenticated ([`Auth`]), loopback included; request bodies
//! are capped at [`MAX_BODY_BYTES`]; every request has a deadline; the number
//! of open connections is bounded; no response or log line carries a raw
//! source spec.
#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::Duration;

use oxrtc_core::{CancellationToken, Hub, Refusals};

mod aac;
mod auth;
pub mod authz;
mod backend;
mod base_path;
mod codecs;
pub mod config;
mod config_file;
mod config_patch;
mod config_v1;
mod control;
mod control_v1;
mod cors;
mod counted;
mod cross_site;
mod debug_heap;
mod debug_query;
mod debug_routes;
mod diagnostics;
mod dot;
mod edge;
mod ffmpeg_routes;
mod ffname;
mod fmp4;
mod forwarded;
mod hls;
mod hooks;
mod hooks_model;
mod ice;
mod info;
mod ingest;
mod ingest_io;
mod linger;
mod listener;
pub mod live;
mod log_ring;
mod login;
mod lookup;
mod mediamtx_deep;
mod mediamtx_pages;
mod mediamtx_paths;
mod metrics_api;
mod metrics_route;
pub mod mjpeg;
mod mp4;
mod mp4_picture;
pub mod onvif;
pub mod origins;
mod outputs;
mod paths_build;
mod paths_conf_json;
mod paths_config_routes;
mod paths_guard;
pub mod paths_json;
mod paths_query;
mod paths_resolve;
mod paths_resolve_routes;
mod paths_routes;
mod paths_store;
mod paths_table;
mod paths_tracks;
mod playback;
mod playback_server;
mod preload;
mod profiling;
mod publish;
mod rawout;
mod recordings;
pub mod reload_routes;
mod resource;
mod routes;
pub mod rtsptoweb;
mod session;
mod slate;
mod slots;
mod snapshot;
mod stack;
mod streams;
mod talk_play;
mod talk_routes;
mod talk_source;
mod talk_state;
mod talk_wire;
mod tls_io;
mod tls_sniff;
mod token_store;
mod ts;
mod unread;
mod v3;
mod web;
mod whip;
pub mod ws;
mod y4m;

/// Harnesses for the fuzz targets (`fuzz/`) and their stable property tests.
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing;

/// The reason a page is told when `api.allow_talk` is off.
pub const TALK_OFF: &str = "talking is switched off (api.allow_talk)";
const TALK_NOT_ALLOWED: &str = "this user may not talk on this stream";

pub use auth::{Auth, Users};
pub use backend::IceRestart;
pub use backend::{
    AnswerError, Answered, FfmpegAllow, FfmpegFilters, FfmpegInputs, FfmpegProbes, FfmpegProcesses, FfmpegSummary,
    HooksBackend, IceSummary, Listing, ProbeError, PublishError, PublishVia, PublisherAnswerer, RawChunks, RawVideo,
    RawVideoError, ResourceError, SnapshotError, Snapshotter, WebRtcAnswerer,
};
pub use codecs::carries;
pub use control::{Command, GO2RTC_API_VERSION, reported_version};
pub use debug_heap::{ProcessProbe, ThreadRow};
pub use debug_routes::profiler_router;
pub use edge::{ALPN, Binding, Edge, serve_on};
#[cfg(unix)]
pub use edge::{UnixGuard, bind_unix};
pub use hls::HlsLimits;
pub use hooks::{MAX_DELIVERIES, TEST_IN_FLIGHT};
pub use hooks_model::{
    CatalogEntry, DeliveryView, EndpointState, EndpointStatus, FlushOutcome, HooksError, HooksStatus, HooksTotals,
    TestOutcome, TestRequest,
};
pub use ingest::PROTOCOL as INGEST_PROTOCOL;
pub use linger::{LINGER_BYTES, LINGER_TIMEOUT};
pub use listener::{
    HANDSHAKE_TIMEOUT, HEAD_TIMEOUT, IDLE_TIMEOUT, MAX_CONNECTIONS, MAX_CONNECTIONS_PER_IP, SHUTDOWN_GRACE,
    ServeLimits, serve, serve_with_limits,
};
pub use live::{Live, Settings, SettingsHandle, Swapped};
pub use log_ring::{LOG_LEVELS, LOG_RING_BYTES, LogEvent, LogRing};
pub use metrics_route::{MetricsSource, metrics_router};
pub use mp4::{MAX_FILENAME_CHARS, Mp4Limits};
pub use onvif::{MAX_ONVIF_BODY, OnvifContext, OnvifDevice, OnvifRequest, OnvifResponse};
pub use origins::{Framing, MAX_ORIGIN_BYTES, MAX_ORIGINS, Origin};
pub use outputs::{Output, serves};
pub use paths_store::{MemoryPaths, PathsBackend, PathsFailure};
pub use paths_table::core_table;
pub use playback::{AudioPlayback, PlaybackError, PlaybackFrame, PlaybackPacing, PlaybackRequest, PlaybackStream};
pub use playback_server::playback_router;
pub use preload::PRELOAD_WAIT;
pub use recordings::PlaybackLimits;
pub use reload_routes::{
    DEFAULT_MIN_RELOAD_INTERVAL, REPORTS_KEPT, ReloadAsk, ReloadFailure, ReloadHandle, ReloadReport, ReloadSourceStamp,
};
pub use resource::TRICKLE_CONTENT_TYPE;
pub use routes::{MAX_BODY_BYTES, MAX_SNAPSHOT_WIDTH, QUICK_TIMEOUT, SLOW_TIMEOUT, router};
pub use rtsptoweb::RtspToWebSettings;
pub use session::{LoginLimits, SECURE_SESSION_COOKIE, SESSION_COOKIE};
pub use snapshot::{MAX_CACHE_AGE, MAX_CACHED, MAX_CACHED_BYTES, go_duration};
pub use streams::PROBE_WAIT;
pub use talk_state::{MAX_TEXT_CHARS, MicAnswer, TalkState};
pub use token_store::FileTokenStore;
pub use web::paths as web_ui_paths;
pub use ws::{OriginPolicy, WsLimits};

pub use preload::PreloadHolds;
use preload::Preloads;

/// What the routes share.
#[derive(Clone)]
pub struct ApiState {
    hub: Arc<Hub>,
    version: Arc<str>,
    /// What a reload may change (F22RL3): read through [`ApiState::settings`],
    /// one snapshot per request.
    live: Live<Settings>,
    answerer: Option<Arc<dyn WebRtcAnswerer>>,
    /// The ingest behind `/api/ws?dst=` (and WHIP): none answers `501`-like errors.
    publisher: Option<Arc<dyn PublisherAnswerer>>,
    snapshotter: Option<Arc<dyn Snapshotter>>,
    /// The hooks engine the `/api/hooks` routes read and drive (F23).
    hooks: Option<Arc<dyn HooksBackend>>,
    /// oxrtc as an ONVIF device on `/onvif/` (F18 OVC3), with its own credential.
    onvif: Option<Arc<dyn OnvifDevice>>,
    /// The pace of `POST /api/hooks/test`.
    hooks_test: Arc<hooks::TestPace>,
    /// What `GET /api/ffmpeg*` asks of the binary (F16 FFAPI1, FFAPI2).
    ffmpeg: Option<Arc<dyn FfmpegProbes>>,
    /// The bounds of those routes: one probe of each kind at a time.
    ffmpeg_pace: Arc<ffmpeg_routes::Pace>,
    playback: Option<Arc<dyn AudioPlayback>>,
    /// The sounds playing on speakers (F12C2).
    plays: Arc<talk_play::Plays>,
    /// Raw video for `GET /api/stream.y4m`.
    raw: Option<Arc<dyn RawVideo>>,
    /// The raw responses open, against their own small bounds.
    y4m: Arc<slots::Slots>,
    /// What a request may ask of the file (`api.y4m_max_pixels`, `api.y4m_max_fps`).
    y4m_limits: y4m::Limits,
    /// The registry and the bounds of `POST /api/stream.ts` and `POST
    /// /api/stream` (F14 TSOUT3); none answers `501`.
    ingests: Option<ingest::Ingests>,
    preloads: Arc<Preloads>,
    preload_wait: Duration,
    /// Offers refused for want of a session slot, reported at most once per
    /// interval: a viewer retrying in a loop must not write one warning per
    /// attempt.
    busy: Refusals,
    /// Handshakes refused for their page's origin, warned about at most once
    /// per interval (a page retrying in a loop is one warning).
    ws_refused_origins: Refusals,
    /// The bounds of `/api/ws`.
    ws_limits: WsLimits,
    /// Its sockets open, against those bounds.
    sockets: Arc<slots::Slots>,
    /// The bounds of `stream.mp4` and `frame.mp4`.
    mp4_limits: Mp4Limits,
    /// Their responses open, against those bounds (`stream.mjpeg`'s too).
    mp4: Arc<slots::Slots>,
    /// The recordings' catalog and the bounds of their routes.
    recordings: Arc<recordings::Recordings>,
    /// The pictures `frame.jpeg` keeps for its `cache`.
    stills: Arc<snapshot::Stills>,
    /// Query values set aside as go2rtc sets them aside, warned about at
    /// most once per interval and route.
    unread: unread::Unread,
    /// The HLS sessions and their bounds.
    hls: Arc<hls::Hls>,
    /// What `GET /api` says of the application.
    facts: Arc<control::AppFacts>,
    /// The log lines `GET /api/log` answers, when the binary keeps them.
    logs: Option<Arc<LogRing>>,
    /// Where `POST /api/restart` and `/api/exit` send their command.
    commands: Option<tokio::sync::mpsc::Sender<Command>>,
    /// Held while `/api/config` reads or writes the file.
    config_lock: Arc<std::sync::Mutex<()>>,
    /// Whether MediaMTX's control API is served under `/v3` (`api.v3`, F21C3).
    v3: bool,
    /// Whether MediaMTX's WebRTC URL layout is served (`api.mediamtx_routes`, F11 WHIPR3).
    mediamtx_routes: bool,
    /// The table of path entries the path API reads and changes (PA2).
    paths: Option<Arc<dyn PathsBackend>>,
    /// The changes it has taken, per address and minute.
    path_changes: Arc<paths_config_routes::Changes>,
    /// The dry run's questions, per address and minute (PA3).
    path_resolves: Arc<paths_config_routes::Changes>,
    /// The core's table of the section last asked about (PA3).
    path_table: Arc<paths_table::TableCache>,
    /// The deadlines of the routes (`api.request_timeout_seconds`, `api.slow_request_timeout_seconds`).
    timeouts: config::ApiTimeouts,
    /// The web interface's login sessions (D58).
    sessions: Arc<session::Sessions>,
    /// The limit on failed logins (D58).
    logins: Arc<session::Logins>,
    /// The rate of `restart` and `kick` per address (F21C1).
    kicks: Arc<control_v1::rate::Kicks>,
    /// The history, the tags and the lock of `/api/v1/config` (F21G3).
    config_v1: Arc<config_v1::Shared>,
    /// The prefix every route is served under (`api.base_path`, D62); empty
    /// for none.
    base_path: Arc<str>,
    /// The peers whose `X-Forwarded-For` is believed (`api.trusted_proxies`, D62).
    trusted_proxies: Arc<oxrtc_net::TrustedProxies>,
    /// The RTSPtoWeb routes and the streams they made (`api.rtsp_to_web`, HASSHM1).
    rtsp_to_web: Arc<rtsptoweb::Shim>,
    /// Where `POST`/`GET /api/reload` ask (`api.allow_reload`, F22RL1);
    /// `None` for a server the binary did not wire one for (every test
    /// harness that does not need it).
    reloader: Option<ReloadHandle>,
    /// What `GET /api/config?effective` shows (F22LD3); `None` answers `501`.
    effective: Option<config::EffectiveView>,
    profiling: Option<Arc<debug_routes::Profiler>>,
    /// What the binary tells of its own process: `GET /api/stack` (F21D4).
    process: Option<Arc<dyn ProcessProbe>>,
    /// One support bundle at a time (`GET /api/v1/diagnostics`, F21D4).
    bundle_gate: Arc<tokio::sync::Semaphore>,
    /// The Prometheus page, when `metrics:` is on (F21O3).
    metrics: Option<Arc<metrics_route::Metrics>>,
    /// What the API counts of its own requests, for that page.
    stats: Arc<metrics_api::ApiStats>,
}

impl std::fmt::Debug for ApiState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiState")
            .field("hub", &self.hub)
            .field("version", &self.version)
            .field("settings", &self.live.snapshot())
            .field("webrtc", &self.answerer.is_some())
            .field("snapshots", &self.snapshotter.is_some())
            .field("hooks", &self.hooks.is_some())
            .field("playback", &self.playback.is_some())
            .field("preloads", &self.preloads.len())
            .field("ws_limits", &self.ws_limits)
            .field("mp4_limits", &self.mp4_limits)
            .field("web_sessions", &self.sessions.len(std::time::Instant::now()))
            .finish()
    }
}

impl ApiState {
    /// The settings in force now: ONE snapshot per request (F22RL3), so that
    /// a request reads its credential, its permissions and its origin policy
    /// from the same configuration even when a reload swaps them meanwhile.
    pub(crate) fn settings(&self) -> Arc<Settings> {
        self.live.snapshot()
    }

    /// Why a page's microphone is refused for this request, when
    /// `api.allow_talk` is off (read now: a reload applies it to the next
    /// offer), for [`WebRtcAnswerer::answer`].
    pub(crate) fn talk_off(&self, grant: Option<&oxrtc_core::auth::Grant>, stream: &str) -> Option<String> {
        use oxrtc_core::auth::{Action, Protocol};
        if !self.settings().permissions.talk {
            return Some(TALK_OFF.to_owned());
        }
        // Two-way audio is the Talk action, not the Read that lets a viewer in.
        grant
            .is_some_and(|g| !g.allows_through(Action::Talk, stream, Protocol::Webrtc))
            .then(|| TALK_NOT_ALLOWED.to_owned())
    }

    /// What the binary's reload component applies a new `api:` section
    /// through (F22RL3): one swap, a changed credential ending the web login
    /// sessions.
    #[must_use]
    pub fn settings_handle(&self) -> SettingsHandle {
        SettingsHandle::new(self.live.clone(), self.sessions.clone())
    }

    /// The API of `hub`, answering `version` on `GET /api`.
    pub fn new(hub: Arc<Hub>, version: &str, auth: Auth) -> Self {
        let max_preloads = hub.limits().max_streams;
        control::started();
        Self {
            hub,
            version: version.into(),
            live: Live::new(Settings::with_auth(auth)),
            answerer: None,
            publisher: None,
            snapshotter: None,
            hooks: None,
            onvif: None,
            hooks_test: Arc::new(hooks::TestPace::new()),
            ffmpeg: None,
            ffmpeg_pace: Arc::new(ffmpeg_routes::Pace::new()),
            playback: None,
            plays: Arc::default(),
            raw: None,
            y4m: Arc::new(slots::Slots::new("y4m response", y4m::MAX_READERS, y4m::MAX_READERS_PER_IP)),
            y4m_limits: y4m::Limits::default(),
            ingests: None,
            preloads: Arc::new(Preloads::new(max_preloads)),
            preload_wait: PRELOAD_WAIT,
            busy: Refusals::new(),
            ws_refused_origins: Refusals::new(),
            ws_limits: WsLimits::default(),
            sockets: Arc::new(ws::sockets(&WsLimits::default())),
            mp4_limits: Mp4Limits::default(),
            mp4: Arc::new(mp4::responses(&Mp4Limits::default())),
            recordings: Arc::default(),
            stills: Arc::default(),
            unread: unread::Unread::new(),
            hls: Arc::new(hls::Hls::new(HlsLimits::default())),
            facts: Arc::default(),
            logs: None,
            commands: None,
            config_lock: Arc::default(),
            v3: true,
            mediamtx_routes: true,
            paths: None,
            path_changes: Arc::new(paths_config_routes::Changes::new()),
            path_resolves: Arc::new(paths_config_routes::Changes::with_limit(
                paths_resolve_routes::QUESTIONS_PER_MINUTE,
            )),
            path_table: Arc::new(paths_table::TableCache::default()),
            timeouts: config::ApiTimeouts::default(),
            sessions: Arc::new(session::Sessions::new(LoginLimits::default())),
            logins: Arc::new(session::Logins::new(LoginLimits::default())),
            kicks: Arc::new(control_v1::rate::Kicks::new()),
            config_v1: Arc::default(),
            base_path: Arc::from(""),
            trusted_proxies: Arc::default(),
            rtsp_to_web: Arc::default(),
            reloader: None,
            effective: None,
            profiling: None,
            process: None,
            bundle_gate: Arc::new(tokio::sync::Semaphore::new(1)),
            metrics: None,
            stats: Arc::default(),
        }
    }

    /// The token store of this server's configuration file (D89): what a
    /// vendor driver keeps its rotated credentials in. It writes only when
    /// the server runs from a file and `api.allow_config_write` allows it
    /// (set the facts and the permissions first), and under the same lock as
    /// the API's own writes to that file.
    pub fn token_store(&self) -> FileTokenStore {
        FileTokenStore::sharing(
            self.facts.config_path.clone(),
            self.settings().permissions.config_write,
            self.config_lock.clone(),
        )
        .following(self.live.clone())
    }

    /// Serves every route under `base_path` (`api.base_path`: `/rtc`, as
    /// [`config::normalize_base_path`] reads it; an invalid prefix is none),
    /// and none outside it.
    pub fn with_base_path(mut self, base_path: &str) -> Self {
        self.base_path = config::normalize_base_path(base_path).unwrap_or_default().into();
        self
    }

    /// The peers whose `X-Forwarded-For` names the client behind them
    /// (`api.trusted_proxies`): the request is then counted, limited and
    /// listed under that client's address, not the proxy's.
    pub fn with_trusted_proxies(mut self, proxies: oxrtc_net::TrustedProxies) -> Self {
        self.trusted_proxies = Arc::new(proxies);
        self
    }

    /// The RTSPtoWeb routes (`api.rtsp_to_web`, `rtsp_to_web_max`,
    /// `rtsp_to_web_idle_s`; on by default, as go2rtc's): whether they answer,
    /// how many streams they may make and how long one is kept with no viewer.
    pub fn with_rtsp_to_web(mut self, settings: RtspToWebSettings) -> Self {
        self.rtsp_to_web = Arc::new(rtsptoweb::Shim::new(settings));
        self
    }

    /// Other bounds for the web interface's logins than
    /// [`LoginLimits::default`] (the sessions open until then are closed).
    pub fn with_login_limits(mut self, limits: LoginLimits) -> Self {
        self.sessions = Arc::new(session::Sessions::new(limits));
        self.logins = Arc::new(session::Logins::new(limits));
        self
    }

    /// The deadlines of the routes (`api.request_timeout_seconds` and
    /// `api.slow_request_timeout_seconds`; the listener's are
    /// [`config::ApiTimeouts::serve_limits`]).
    pub fn with_timeouts(mut self, timeouts: config::ApiTimeouts) -> Self {
        self.timeouts = timeouts;
        self
    }

    /// Whether the web interface's pages are served (`api.web_ui`; on by
    /// default, as go2rtc's).
    pub fn with_web_ui(self, on: bool) -> Self {
        self.live.update(|s| s.web_ui = on);
        self
    }

    /// Whether MediaMTX's control API is served under `/v3` (`api.v3`; on by
    /// default).
    pub fn with_v3(mut self, on: bool) -> Self {
        self.v3 = on;
        self
    }

    /// Whether MediaMTX's WebRTC URL layout is served: `/<name>/whip`, `/whep`,
    /// `/publish`, the player page (`api.mediamtx_routes`; on by default).
    pub fn with_mediamtx_routes(mut self, on: bool) -> Self {
        self.mediamtx_routes = on;
        self
    }

    /// Which sites may frame the web interface's pages
    /// (`api.frame_ancestors`; this server's own by default).
    pub fn with_frame_ancestors(self, framing: Framing) -> Self {
        self.live.update(|s| s.framing = framing);
        self
    }

    /// What the binary tells of its own process (resident memory, threads),
    /// for `GET /api/stack` (F21D4).
    #[must_use]
    pub fn with_process(mut self, process: Arc<dyn ProcessProbe>) -> Self {
        self.process = Some(process);
        self
    }

    /// The log lines `GET /api/log` answers.
    #[must_use]
    pub fn with_logs(mut self, logs: Arc<LogRing>) -> Self {
        self.logs = Some(logs);
        self
    }

    /// Where `POST /api/restart` and `POST /api/exit` send their
    /// [`Command`], once their answer is written (refused `501` without).
    pub fn with_commands(mut self, commands: tokio::sync::mpsc::Sender<Command>) -> Self {
        self.commands = Some(commands);
        self
    }

    /// Which routes that change the server answer (`api.allow_*`, D48;
    /// [`config::Permissions::default`] otherwise).
    pub fn with_permissions(self, permissions: config::Permissions) -> Self {
        self.live.update(|s| s.permissions = permissions);
        self
    }

    /// The configuration file the server runs from, as `GET /api` names it.
    pub fn with_config_path(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        Arc::make_mut(&mut self.facts).config_path = Some(path.into());
        self
    }

    /// What `GET /api`'s `version` says (`api.reported_version`; go2rtc's
    /// API version by default).
    pub fn with_reported_version(self, reported: config::ReportedVersion) -> Self {
        self.live.update(|s| s.reported = reported);
        self
    }

    /// The RTMP listener's address, as `GET /api` gives it (`rtmp.listen`).
    pub fn with_rtmp_listen(mut self, listen: impl Into<String>) -> Self {
        Arc::make_mut(&mut self.facts).rtmp_listen = Some(listen.into());
        self
    }

    /// The RTSP server's address, as `GET /api` gives it (`rtsp.listen`).
    pub fn with_rtsp_listen(mut self, listen: impl Into<String>) -> Self {
        Arc::make_mut(&mut self.facts).rtsp_listen = Some(listen.into());
        self
    }

    /// Which pages may open `/api/ws` ([`OriginPolicy::from_config`] of
    /// `api.origin`).
    pub fn with_ws_origin(self, origin: OriginPolicy) -> Self {
        self.live.update(|s| s.ws_origin = origin);
        self
    }

    /// Other bounds for `/api/ws` than [`WsLimits::default`].
    pub fn with_ws_limits(mut self, limits: WsLimits) -> Self {
        self.sockets = Arc::new(ws::sockets(&limits));
        self.ws_limits = limits;
        self
    }

    /// Other bounds for `stream.mp4` and `frame.mp4` than
    /// [`Mp4Limits::default`].
    pub fn with_mp4_limits(mut self, limits: Mp4Limits) -> Self {
        self.mp4 = Arc::new(mp4::responses(&limits));
        self.mp4_limits = limits;
        self
    }

    /// Where the recording routes read the recordings from (none kept by
    /// default).
    pub fn with_recordings(mut self, catalog: Arc<dyn oxrtc_playback::Catalog>) -> Self {
        self.recordings = Arc::new(recordings::Recordings::new(catalog, self.recordings.limits));
        self
    }

    /// Other bounds for the recording routes than [`PlaybackLimits::default`].
    pub fn with_playback_limits(mut self, limits: PlaybackLimits) -> Self {
        self.recordings = Arc::new(recordings::Recordings::new(self.recordings.catalog.clone(), limits));
        self
    }

    /// Other bounds for HLS than [`HlsLimits::default`].
    pub fn with_hls_limits(mut self, limits: HlsLimits) -> Self {
        self.hls = Arc::new(hls::Hls::new(limits));
        self
    }

    /// Where `POST`/`GET /api/reload` ask (`api.allow_reload`, F22RL1); the
    /// binary builds one around its reload task's channel
    /// ([`ReloadHandle::new`]). Without it both routes answer `501`.
    pub fn with_reloader(mut self, reloader: ReloadHandle) -> Self {
        self.reloader = Some(reloader);
        self
    }

    /// The configuration `GET /api/config?effective` shows (F22LD3): the
    /// binary keeps the cell current across reloads.
    pub fn with_effective(mut self, view: config::EffectiveView) -> Self {
        self.effective = Some(view);
        self
    }

    /// Enables `POST /api/webrtc` and the session resources it names.
    pub fn with_webrtc(mut self, answerer: Arc<dyn WebRtcAnswerer>) -> Self {
        self.answerer = Some(answerer);
        self
    }

    /// Enables publishers over `/api/ws?dst=` (WHIPR2).
    pub fn with_publisher(mut self, publisher: Arc<dyn PublisherAnswerer>) -> Self {
        self.publisher = Some(publisher);
        self
    }

    /// Enables `POST /api/stream.ts` and `POST /api/stream` (F14 TSOUT3): the
    /// senders are admitted through `registry` under [`INGEST_PROTOCOL`], and
    /// held to `settings`. They still answer `403` until `api.allow_ingest`.
    pub fn with_ingest(mut self, registry: Arc<oxrtc_core::Ingest>, settings: &config::IngestSettings) -> Self {
        self.ingests = Some(ingest::Ingests::new(registry, settings));
        self
    }

    /// Enables `GET /api/stream.y4m`.
    pub fn with_raw_video(mut self, raw: Arc<dyn RawVideo>) -> Self {
        self.raw = Some(raw);
        self
    }

    /// What `GET /api/stream.y4m` may be asked for: the most pixels in a picture
    /// (`api.y4m_max_pixels`) and the most pictures a second (`api.y4m_max_fps`).
    pub fn with_raw_limits(mut self, max_pixels: u64, max_fps: u32) -> Self {
        self.y4m_limits = y4m::Limits { max_pixels, max_fps };
        self
    }

    /// Enables `GET /api/frame.jpeg`.
    pub fn with_snapshots(mut self, snapshotter: Arc<dyn Snapshotter>) -> Self {
        self.snapshotter = Some(snapshotter);
        self
    }

    /// Serves `/onvif/` over `device`, outside the API's credential: the device
    /// authenticates its callers itself (D199).
    pub fn with_onvif(mut self, device: Arc<dyn OnvifDevice>) -> Self {
        self.onvif = Some(device);
        self
    }

    /// Enables the `/api/hooks` routes over the hooks engine.
    pub fn with_hooks(mut self, hooks: Arc<dyn HooksBackend>) -> Self {
        self.hooks = Some(hooks);
        self
    }

    /// Gives the path routes (`/api/paths/config`, `/api/paths/defaults`) the
    /// table they read and change; without one they answer `501`.
    pub fn with_paths(mut self, paths: Arc<dyn PathsBackend>) -> Self {
        self.paths = Some(paths);
        self
    }

    /// Enables `GET /api/ffmpeg`, `/api/ffmpeg/devices`, `/api/ffmpeg/hardware`
    /// and `/api/ffmpeg/files` over the binary's FFmpeg probes.
    pub fn with_ffmpeg(mut self, probes: Arc<dyn FfmpegProbes>) -> Self {
        self.ffmpeg = Some(probes);
        self
    }

    /// The player of sounds the playback routes use (F12C).
    pub fn with_playback(mut self, playback: Arc<dyn AudioPlayback>) -> Self {
        self.playback = Some(playback);
        self
    }

    /// The player of sounds, when the binary gave one.
    #[must_use]
    pub fn playback(&self) -> Option<&Arc<dyn AudioPlayback>> {
        self.playback.as_ref()
    }

    /// How long `PUT /api/preload` waits for tracks ([`PRELOAD_WAIT`] by
    /// default; capped at it).
    pub fn with_preload_wait(mut self, wait: Duration) -> Self {
        self.preload_wait = wait.min(PRELOAD_WAIT);
        self
    }

    /// Holds the preloads of the configuration (`preload:`, go2rtc's), each
    /// in a task of its own, asked again until it holds (see `Preloads::keep`);
    /// they end with `stop`, or when a request releases or replaces them.
    pub fn hold_preloads(&self, items: Vec<(String, String)>, stop: &CancellationToken) {
        self.preloads.keep(&self.hub, items, self.preload_wait, stop);
    }

    /// What holds streams open from the start, to be kept by something the
    /// state itself holds (the path table's backend): a clone of the whole
    /// state there would keep it, and what it serves, alive for ever.
    #[must_use]
    pub fn preload_holds(&self) -> PreloadHolds {
        PreloadHolds::new(Arc::clone(&self.preloads), Arc::clone(&self.hub), self.preload_wait)
    }

    /// Releases every preload (at shutdown).
    pub fn release_preloads(&self) {
        self.preloads.clear();
    }
}
