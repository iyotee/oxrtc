//! Wiring: one hub, its drivers, the three listeners, the configured streams.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use oxrtc_api::config::{Config, QueueLimits, RtspTransport};
use oxrtc_api::{ApiState, Auth, ServeLimits};
use oxrtc_core::{CancellationToken, Drivers, Hub, Limits, PushOrigin, QueueBudget};
use oxrtc_ffmpeg::{FfmpegConfig, FfmpegFactory, InputPolicy, RawVideo, Stills};
use oxrtc_http_client::{HttpClientConfig, HttpFactory};
use oxrtc_rtsp_client::{ClientTransport, RtspClientConfig, RtspFactory};
use oxrtc_rtsp_server::{LowerTransport, ReadAuth, RtspServer, RtspServerConfig, UdpSettings};
use oxrtc_webrtc::source::PullFactory;
use oxrtc_webrtc::{WebRtcClient, WebRtcConfig, WebRtcServer};
use tokio::net::TcpListener;
use tokio_util::task::TaskTracker;

use crate::backends::{Answerer, LateFactory, RawY4m, ServerTarget, Snapshots, WavBodies, ice_servers, pull_defaults};
use crate::listen;

/// How long [`App::shutdown`] waits for the servers' tasks.
pub const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(4);

/// The version `GET /api` answers.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Why the server cannot start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// The configuration cannot be used as it is.
    #[error("{0}")]
    Config(String),
    /// A listener could not be bound (the port is in use, the address is not
    /// local...).
    #[error("cannot listen on {addr} ({what}): {source}")]
    Bind {
        /// `api.listen`, `rtsp.listen` or `webrtc.listen` (`api.tls_listen`,
        /// `rtsp.tls_listen`, `playback.listen`, `playback.tls_listen`).
        what: &'static str,
        /// The address.
        addr: SocketAddr,
        /// What the system said.
        source: std::io::Error,
    },
    /// The Unix socket `api.unix_listen` names could not be bound.
    #[error("cannot listen on the Unix socket api.unix_listen: {0}")]
    BindUnix(std::io::Error),
}

/// The addresses actually bound (port 0 resolved).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Addresses {
    /// The HTTP API (TCP): `api.listen`; when that is empty (HTTPS or a Unix
    /// socket alone), the HTTPS one's, else an unspecified address, port 0.
    pub api: SocketAddr,
    /// The HTTPS API (`api.tls_listen`), when there is one.
    pub api_tls: Option<SocketAddr>,
    /// The RTSPS server (`rtsp.tls_listen`), when there is one.
    pub rtsp_tls: Option<SocketAddr>,
    /// The playback listener (`playback.listen`), when there is one.
    pub playback: Option<SocketAddr>,
    /// The same over HTTPS (`playback.tls_listen`).
    pub playback_tls: Option<SocketAddr>,
    /// The RTSP server (TCP).
    pub rtsp: SocketAddr,
    /// The RTMP listener (`rtmp.listen`), when there is one.
    pub rtmp: Option<SocketAddr>,
    /// WebRTC media (UDP).
    pub webrtc: SocketAddr,
    /// The profiler's listener of its own (`profiling.listen`), when it has one.
    pub profiling: Option<SocketAddr>,
    /// The metrics page's listener of its own (`metrics.listen`), when it has one.
    pub metrics: Option<SocketAddr>,
}

/// What a start knows besides the configuration.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    /// The file the configuration was read from (`GET /api`'s `config_path`,
    /// and what `/api/config` reads and writes).
    pub config_path: Option<PathBuf>,
    /// The log lines `GET /api/log` answers.
    pub logs: Option<Arc<oxrtc_api::LogRing>>,
    /// Where `POST /api/restart` and `/api/exit` send their command.
    pub commands: Option<tokio::sync::mpsc::Sender<oxrtc_api::Command>>,
    /// Where `POST /api/reload` sends its request (the task of
    /// [`crate::reload::serve`] reads the other end); without it the route
    /// answers `501`.
    pub reload: Option<tokio::sync::mpsc::Sender<oxrtc_api::ReloadAsk>>,
    /// What `GET /api/config?effective` shows (F22LD3); the supervisor keeps
    /// it current across reloads. Without it the route answers `501`.
    pub effective: Option<oxrtc_api::config::EffectiveView>,
}

/// A running server.
pub struct App {
    hub: Arc<Hub>,
    api: ApiState,
    webrtc: Arc<WebRtcServer>,
    /// The WebRTC client engine pulled sources are built on (F29).
    peers: Arc<WebRtcClient>,
    cancel: CancellationToken,
    tasks: TaskTracker,
    addrs: Addresses,
    reload: Option<oxrtc_api::ReloadHandle>,
    /// The recorders of `record:` (F19), when it is enabled.
    recording: Option<crate::record::Recording>,
    /// What a reload moves of the ONVIF device, when one is served (F22RL3).
    onvif: Option<crate::onvif_device::Guard>,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App").field("addrs", &self.addrs).field("hub", &self.hub).finish_non_exhaustive()
    }
}

/// The FFmpeg executable: `ffmpeg.bin`, else `$OXRTC_FFMPEG`, else `ffmpeg`
/// from the `PATH` (go2rtc's default).
pub fn ffmpeg_bin(configured: Option<&Path>, env: Option<OsString>) -> PathBuf {
    match (configured, env) {
        (Some(path), _) => path.to_owned(),
        (None, Some(env)) if !env.is_empty() => PathBuf::from(env),
        _ => PathBuf::from("ffmpeg"),
    }
}

/// Adds every configured stream, those of `streams:` and the literal entries
/// of `paths:` that give sources (`crate::paths`); a refused one is logged
/// (redacted) and skipped. Returns what `paths:` asks to hold from the start
/// (`sourceOnDemand: no`), as the preloads it joins.
fn add_streams(hub: &Hub, config: &Config, plan: &crate::paths::Plan) -> Vec<(String, String)> {
    let mut added = 0usize;
    let mut held = Vec::new();
    for (name, sources) in &plan.streams {
        match hub.upsert(name, sources) {
            Ok(_) => {
                added += 1;
                if plan.held.contains(name) && !config.preload.iter().any(|(preloaded, _)| preloaded == name) {
                    held.push((name.clone(), String::new()));
                }
            }
            Err(error) => {
                let reason = oxrtc_core::spec::redact(&error.to_string());
                tracing::warn!(stream = %name, "streams: refused: {reason}");
            }
        }
    }
    tracing::info!(added, configured = plan.streams.len(), "streams: configured");
    if plan.entries > 0 {
        tracing::info!(entries = plan.entries, patterns = plan.patterns, "paths: configured");
    }
    for note in &plan.notes {
        tracing::warn!("{note}");
    }
    held
}

/// Starts every push of `publish:` (D87). One of a stream that does not exist
/// waits for it, which is said; a refused one - a scheme nothing pushes to, a
/// bad address, a bound reached - is logged with its reason and skipped.
fn add_pushes(hub: &Hub, config: &Config) {
    for (name, destinations) in &config.publish.pushes {
        for destination in destinations {
            match hub.add_push(name, destination, PushOrigin::Configured) {
                Ok(_) if hub.get(name).is_none() => {
                    tracing::warn!(stream = %name, "publish: no such stream yet: the push waits for it");
                }
                Ok(_) => {}
                Err(refusal) => {
                    let reason = oxrtc_core::spec::redact(&refusal.to_string());
                    tracing::warn!(stream = %name, "publish: refused: {reason}");
                }
            }
        }
    }
}

/// The listeners of this server, as the HLS client's address policy
/// ([`oxrtc_http_client::Policy`], D238) refuses to be pointed at: their
/// ports, the addresses they are bound to that are not loopback, and which of
/// the ports listen on every address of the host (`0.0.0.0`, `[::]`).
fn own_endpoints(listeners: impl Iterator<Item = SocketAddr>) -> oxrtc_http_client::OwnEndpoints {
    let mut own = oxrtc_http_client::OwnEndpoints::default();
    for addr in listeners {
        if !own.ports.contains(&addr.port()) {
            own.ports.push(addr.port());
        }
        if addr.ip().is_unspecified() {
            if !own.wildcard.contains(&addr.port()) {
                own.wildcard.push(addr.port());
            }
        } else if !addr.ip().is_loopback() && !own.addrs.contains(&addr.ip()) {
            own.addrs.push(addr.ip());
        }
    }
    own
}

/// The RTSP server's settings: `rtsp.listen` and the oxrtc-only limits.
fn rtsp_config(config: &Config, listen: SocketAddr) -> RtspServerConfig {
    let defaults = RtspServerConfig::default();
    RtspServerConfig {
        listen,
        trusted_proxies: config.rtsp.trusted_proxies.clone(),
        max_connections: config.rtsp.max_connections.unwrap_or(defaults.max_connections),
        transports: config.rtsp.transports.iter().map(lower_transport).collect(),
        max_connections_per_ip: config.rtsp.max_connections_per_ip.unwrap_or(defaults.max_connections_per_ip),
        // Both halves or none: the configuration refused anything else.
        auth: match (&config.rtsp.username, &config.rtsp.password) {
            (Some(user), Some(password)) => Some(ReadAuth::new(user, password).local(config.rtsp.local_auth)),
            _ => None,
        },
        // What the transcodes' FFmpeg waits on its input: a transcode's
        // answer is never held for the pace of its pictures past it (D36).
        transcode_timeout: oxrtc_ffmpeg::input_timeout(&config.ffmpeg.templates),
        allow_talk: config.rtsp.allow_talk,
        request_timeout: seconds(config.rtsp.request_timeout_seconds, defaults.request_timeout),
        session_timeout: seconds(config.rtsp.session_timeout_seconds, defaults.session_timeout),
        setup_play_timeout: seconds(config.rtsp.setup_play_timeout_seconds, defaults.setup_play_timeout),
        max_payload: config.rtsp.pkt_size.unwrap_or(defaults.max_payload),
        // An address that does not parse is refused at start, before this.
        udp: udp_settings(config).ok().flatten(),
        ..defaults
    }
}

/// The shared UDP sockets of `rtsp.udp_listen`, `udp_max_payload` and
/// `udp_buffer_kib`; none when no address is given.
fn udp_settings(config: &Config) -> Result<Option<UdpSettings>, String> {
    let Some(text) = &config.rtsp.udp_listen else { return Ok(None) };
    let listen = listen::parse("rtsp.udp_listen", text)?;
    Ok(Some(UdpSettings {
        listen,
        max_datagram: config.rtsp.udp_max_payload.unwrap_or(oxrtc_rtsp_server::DEFAULT_MAX_DATAGRAM),
        buffer_kib: config.rtsp.udp_buffer_kib.unwrap_or(oxrtc_rtsp_server::DEFAULT_BUFFER_KIB),
    }))
}

/// What the RTSP server names a transport of `rtsp.transports`.
fn lower_transport(transport: RtspTransport) -> LowerTransport {
    match transport {
        RtspTransport::Tcp => LowerTransport::Tcp,
        RtspTransport::Udp => LowerTransport::Udp,
        RtspTransport::Multicast => LowerTransport::Multicast,
    }
}

/// The WebRTC server's settings: `webrtc.listen`, `webrtc.candidates`,
/// `webrtc.ice_servers` and the oxrtc-only limits.
fn webrtc_config(config: &Config, listen: SocketAddr) -> WebRtcConfig {
    let defaults = WebRtcConfig::default();
    WebRtcConfig {
        listen,
        candidates: config.webrtc.candidates.clone(),
        filters: webrtc_filters(&config.webrtc.filters),
        ice_servers: ice_servers(&config.webrtc.ice_servers),
        max_sessions: config.webrtc.max_sessions.unwrap_or(defaults.max_sessions),
        max_sessions_per_ip: config.webrtc.max_sessions_per_ip.unwrap_or(defaults.max_sessions_per_ip),
        playout: playout(config, defaults.playout),
        publish: publish_config(config, &defaults.publish),
        microphone_off: (!config.webrtc.allow_microphone)
            .then(|| "microphones are switched off (webrtc.allow_microphone)".to_owned()),
        microphone_max_per_ip: config.talk.per_ip(),
        ..defaults
    }
}

/// The publishers' side of `webrtc:`: its limits and timings.
fn publish_config(config: &Config, defaults: &oxrtc_webrtc::PublishConfig) -> oxrtc_webrtc::PublishConfig {
    let webrtc = &config.webrtc;
    let millis =
        |value: Option<u64>, default: std::time::Duration| value.map_or(default, std::time::Duration::from_millis);
    oxrtc_webrtc::PublishConfig {
        max_publishers: webrtc.max_publishers.unwrap_or(defaults.max_publishers),
        max_publishers_per_ip: webrtc.max_publishers_per_ip.unwrap_or(defaults.max_publishers_per_ip),
        max_mbps: webrtc.publish_max_mbps.unwrap_or(defaults.max_mbps),
        track_gather_timeout: millis(webrtc.track_gather_timeout_ms, defaults.track_gather_timeout),
        handshake_timeout: millis(webrtc.handshake_timeout_ms, defaults.handshake_timeout),
    }
}

/// `webrtc.filters` as the WebRTC server takes them: the parser has checked every
/// address and network, so what does not read is left out.
fn webrtc_filters(filters: &oxrtc_api::config::WebRtcFilters) -> oxrtc_webrtc::Filters {
    oxrtc_webrtc::Filters {
        candidates: filters.candidates.clone(),
        loopback: filters.loopback,
        networks: filters
            .networks
            .as_ref()
            .map(|list| list.iter().filter_map(|name| oxrtc_webrtc::Network::parse(name)).collect()),
        interfaces: filters.interfaces.clone(),
        ips: filters.ips.clone(),
        udp_ports: filters.udp_ports,
    }
}

/// The connector of pulled WebRTC sessions: `webrtc.max_pull_sessions`.
fn pull_connector(config: &Config) -> WebRtcClient {
    WebRtcClient::new(config.webrtc.max_pull_sessions.unwrap_or(oxrtc_core::DEFAULT_MAX_PULL_SESSIONS))
}

/// `webrtc.lip_sync`, `webrtc.max_sound_late_ms`, `webrtc.sound_lag_ms` (D30)
/// and `webrtc.stall_hold_ms` (D70): `0` sends all the sound, dates it when
/// it arrived, or never holds a picture for a late keyframe; an absent key
/// keeps the server's value.
fn playout(config: &Config, defaults: oxrtc_webrtc::Playout) -> oxrtc_webrtc::Playout {
    let late = match config.webrtc.max_sound_late_ms {
        Some(0) => None,
        Some(ms) => Some(std::time::Duration::from_millis(ms)),
        None => defaults.sound_late_max,
    };
    let sound_lag = config.webrtc.sound_lag_ms.map_or(defaults.sound_lag, std::time::Duration::from_millis);
    let stall_hold_max = config.webrtc.stall_hold_ms.map_or(defaults.stall_hold_max, std::time::Duration::from_millis);
    oxrtc_webrtc::Playout {
        lip_sync: config.webrtc.lip_sync,
        sound_late_max: late,
        sound_lag,
        stall_hold_max,
        ..defaults
    }
}

/// A whole number of seconds over a default.
fn seconds(configured: Option<usize>, default: Duration) -> Duration {
    configured.map_or(default, |s| Duration::from_secs(s as u64))
}

/// A MiB count in bytes (the parser bounds it: `config::MAX_MIB`).
fn mib(count: usize) -> usize {
    count.saturating_mul(1024 * 1024)
}

/// A queue budget: the configured parts over the default's.
fn queue_budget(configured: QueueLimits, default: QueueBudget) -> QueueBudget {
    QueueBudget {
        max_bytes: configured.max_mib.map_or(default.max_bytes, mib),
        max_age: configured.max_seconds.map_or(default.max_age, |s| Duration::from_secs(s as u64)),
    }
}

/// The hub's limits: the oxrtc-only keys of `api:` (D16) and the queue
/// budgets of `rtsp:` and `webrtc:` (D15), each over its default.
/// The sound adapter's settings: each key of `talk:` over its default.
pub(crate) fn talk_settings(talk: &oxrtc_api::config::TalkSection) -> oxrtc_talk::Settings {
    let defaults = oxrtc_talk::Settings::default();
    oxrtc_talk::Settings {
        max_lead: talk.max_lead_ms.map_or(defaults.max_lead, |ms| std::time::Duration::from_millis(ms as u64)),
        volume: talk.volume_percent.map_or(defaults.volume, |percent| percent as f32 / 100.0),
        ..defaults
    }
}

pub(crate) fn hub_limits(config: &Config) -> Limits {
    let defaults = Limits::default();
    let streams = config.api.streams;
    Limits {
        max_streams: streams.max_streams.unwrap_or(defaults.max_streams),
        max_dynamic_streams: streams.max_dynamic_streams.unwrap_or(defaults.max_dynamic_streams),
        max_consumers_per_stream: streams.max_consumers_per_stream.unwrap_or(defaults.max_consumers_per_stream),
        max_frame_bytes: streams.max_frame_mib.map_or(defaults.max_frame_bytes, mib),
        gop_cache_bytes: streams.gop_cache_mib.map_or(defaults.gop_cache_bytes, mib),
        idle_grace: streams.idle_grace_ms.map_or(defaults.idle_grace, Duration::from_millis),
        transcode_idle_grace: streams
            .transcode_idle_grace_ms
            .map_or(defaults.transcode_idle_grace, Duration::from_millis),
        live_queue: queue_budget(config.webrtc.queue, defaults.live_queue),
        recorder_queue: queue_budget(config.rtsp.queue, defaults.recorder_queue),
        talk: config.talk.limits(),
        push: config.publish.limits(),
        ..defaults
    }
}

/// The API listener's bounds.
fn serve_limits(config: &Config) -> ServeLimits {
    let defaults = ServeLimits::default();
    config.api.timeouts.serve_limits(ServeLimits {
        max_connections: config.api.max_connections.unwrap_or(defaults.max_connections),
        max_connections_per_ip: config.api.max_connections_per_ip.unwrap_or(defaults.max_connections_per_ip),
        ..defaults
    })
}

/// `rtsp.client.transport`, or why a start refuses it (shared with
/// [`crate::check::check_config`], which a reload runs before it applies).
pub(crate) fn client_transport(config: &Config) -> Result<ClientTransport, String> {
    let transport = ClientTransport::parse(&config.rtsp.client.transport).unwrap_or_default();
    match transport.pending() {
        Some(step) => Err(format!(
            "rtsp.client.transport: {} is not done yet (step {step}); this client reads over TCP",
            transport.as_str()
        )),
        None => Ok(transport),
    }
}

pub(crate) fn bind_error(what: &'static str, addr: SocketAddr) -> impl FnOnce(std::io::Error) -> StartError {
    move |source| StartError::Bind { what, addr, source }
}

impl App {
    /// Checks the configuration, binds every listener, then serves and adds
    /// the configured streams. Nothing is served unless every listener could
    /// be bound. `ffmpeg_env` is `$OXRTC_FFMPEG`.
    pub async fn start(config: &Config, ffmpeg_env: Option<OsString>) -> Result<Self, StartError> {
        Self::start_with(config, ffmpeg_env, Launch::default()).await
    }

    /// [`App::start`], with what the binary knows besides the configuration.
    pub async fn start_with(config: &Config, ffmpeg_env: Option<OsString>, launch: Launch) -> Result<Self, StartError> {
        let auth = Auth::from_config(&config.api).map_err(|e| StartError::Config(e.to_string()))?;
        if auth == Auth::Unauthenticated {
            // D7: an open API is an explicit opt-in, and a logged one.
            tracing::warn!("api: no credentials (api.allow_unauthenticated: true): every caller controls the server");
        }
        // The ONVIF device, outside the API's credential and with its own (D199).
        let onvif_device = crate::onvif_device::build(config, &auth, launch.config_path.as_deref())?;
        // A default no source could be read with stops the start, as
        // `rtsp.transports` does: not a server that is up with every camera
        // refused one by one (a file may not run with a transport missing).
        let client_transport = client_transport(config).map_err(StartError::Config)?;
        // `streams:` and `paths:` meet: refused here, before anything binds.
        let path_plan = crate::paths::plan(config).map_err(StartError::Config)?;
        // The certificates first: a bad key stops the start, naming the key.
        let api_tls = config.api.tls.server("api", oxrtc_api::ALPN).map_err(|e| StartError::Config(e.to_string()))?;
        let rtsp_tls = config.rtsp.tls.server("rtsp", &[]).map_err(|e| StartError::Config(e.to_string()))?;
        // An empty `api.listen` (go2rtc's way to serve HTTPS or a Unix socket
        // alone) is taken when something else serves the API.
        let api_addr = if config.api.listen.trim().is_empty()
            && (config.api.tls.listen.is_some() || config.api.unix_listen.is_some())
        {
            None
        } else {
            Some(listen::parse("api.listen", &config.api.listen).map_err(StartError::Config)?)
        };
        let api_tls_addr = match (&api_tls, &config.api.tls.listen) {
            (Some(_), Some(listen)) => Some(listen::parse("api.tls_listen", listen).map_err(StartError::Config)?),
            _ => None,
        };
        let rtsp_tls_addr = match (&rtsp_tls, &config.rtsp.tls.listen) {
            (Some(_), Some(listen)) => Some(listen::parse("rtsp.tls_listen", listen).map_err(StartError::Config)?),
            _ => None,
        };
        let rtsp_addr = listen::parse("rtsp.listen", &config.rtsp.listen).map_err(StartError::Config)?;
        udp_settings(config).map_err(StartError::Config)?;
        let webrtc_addr = listen::parse("webrtc.listen", &config.webrtc.listen).map_err(StartError::Config)?;

        // Before the drivers: a pulled source's factory is built on it.
        let peers = Arc::new(pull_connector(config));
        let rtsp_factory =
            LateFactory::new(&["rtsp", "rtsps", "rtspx", "rtsp+ws", "rtsps+ws", "rtsp+http", "rtsps+http"]);
        let ffmpeg_factory = LateFactory::new(&["ffmpeg"]);
        let mut drivers = Drivers::new();
        drivers.register(rtsp_factory.clone());
        drivers.register(ffmpeg_factory.clone());
        // Webcams need nothing the server binds: registered as they are.
        let http = HttpFactory::new(HttpClientConfig {
            policy: oxrtc_http_client::Policy {
                allow_private: config.sources.hls_allow_private_targets(),
                own: own_endpoints(
                    [api_addr, api_tls_addr, Some(rtsp_addr), rtsp_tls_addr, Some(webrtc_addr)].into_iter().flatten(),
                ),
            },
            ..HttpClientConfig::default()
        });
        let bodies = http.bodies();
        drivers.register(Arc::new(http));
        // Pulled WebRTC sources (F29): `webrtc:`, `whep://` and `wheps://`, on
        // the client engine; their signalling dialects register in
        // `DialectRegistry::standard` as their steps land.
        let pull = PullFactory::new(peers.clone()).with_defaults(pull_defaults(&config.webrtc));
        // `PUT /api/webrtc/ice` reaches the sessions this factory opens too.
        let pull_servers = pull.defaults();
        drivers.register(Arc::new(pull));
        // Home Assistant: one shared connection per instance (N-HASS, HASAPI1).
        drivers.register(
            crate::hass::factory(&config.hass, peers.clone(), pull_servers.clone()).map_err(StartError::Config)?,
        );
        // RTMP sources pulled from a camera or a server (F10 CLI3).
        drivers.register(Arc::new(oxrtc_rtmp::RtmpFactory::new(Vec::new())));
        // Sources that listen: an encoder pushes RTP at a port (RAWNET2).
        drivers.register(Arc::new(oxrtc_rawnet::RawnetFactory::new(
            config.sources.registry(),
            config.sources.udp_read_buffer_kib(),
        )));
        let hub = Hub::new(drivers, hub_limits(config));
        // One budget for every reader that writes over HTTP or a WebSocket (D45).
        let output_memory = crate::memory::budget(config);
        hub.set_output_memory(output_memory.clone());
        // A camera's picture encoded in H.264 for a reader that cannot decode
        // it, one FFmpeg per stream, unless the file turns it off (D57, CDC5).
        // `h265_to_h264` is the key's earlier name.
        let fallback = config.ffmpeg.video_fallback.or(config.ffmpeg.h265_to_h264);
        if fallback.unwrap_or(oxrtc_ffmpeg::DEFAULT_VIDEO_FALLBACK) {
            hub.set_h264_transcode(h264_transcode_source);
        }
        // What a microphone or a file sends to a speaker, turned into what the
        // speaker takes, in process (F12A2, D207), unless the file turns it off.
        if config.talk.enabled.unwrap_or(true) {
            hub.set_talk_adapter(Arc::new(oxrtc_talk::AudioAdapter::new(talk_settings(&config.talk))));
        }

        // The slates of `always_available:` (F24P2): the section's files are
        // read here, bounded, and what a stream shows while its source is away
        // is asked of the section by name (a stream made later is covered).
        let always = Arc::new(
            config
                .always_available
                .load()
                .map_err(|error| StartError::Config(oxrtc_core::spec::redact(&error.to_string())))?,
        );
        if crate::gap::install(&hub, &always) {
            tracing::info!("always_available: slates on for the streams the section names");
        }

        let cancel = CancellationToken::new();
        let api_listener = match api_addr {
            Some(addr) => Some(TcpListener::bind(addr).await.map_err(bind_error("api.listen", addr))?),
            None => None,
        };
        let api_tls_listener = match api_tls_addr {
            Some(addr) => Some(TcpListener::bind(addr).await.map_err(bind_error("api.tls_listen", addr))?),
            None => None,
        };
        #[cfg(unix)]
        let api_unix = match &config.api.unix_listen {
            Some(path) => Some(oxrtc_api::bind_unix(Path::new(path)).map_err(StartError::BindUnix)?),
            None => None,
        };
        #[cfg(not(unix))]
        if config.api.unix_listen.is_some() {
            tracing::warn!("api.unix_listen: Unix sockets are not served on this platform, ignored");
        }
        let mut rtsp_settings = rtsp_config(config, rtsp_addr);
        let ingest = crate::ingest::build(config, &hub);
        rtsp_settings.ingest = crate::ingest::rtsp_ingest(config, &ingest);
        if let (Some(server), Some(listen)) = (rtsp_tls, rtsp_tls_addr) {
            rtsp_settings.tls = Some(oxrtc_rtsp_server::TlsListener { listen, server });
        }
        let rtsp = RtspServer::bind(rtsp_settings, hub.clone()).await.map_err(bind_error("rtsp.listen", rtsp_addr))?;
        let webrtc = WebRtcServer::bind(webrtc_config(config, webrtc_addr), cancel.clone())
            .await
            .map_err(bind_error("webrtc.listen", webrtc_addr))?;
        let webrtc = Arc::new(webrtc);
        let playback_listeners = crate::recordings::bind(config).await?;
        let (playback_bound, playback_tls_bound) = playback_listeners.local();
        let profiling_listener = crate::diag::bind(config).await?;
        let metrics_listener = crate::observe::bind(config).await?;
        let rtmp = crate::rtmp::bind(config).await?;
        let onvif_listener = crate::onvif_device::bind(config, onvif_device.as_ref()).await?;
        let unspecified = SocketAddr::from(([0, 0, 0, 0], 0));
        let api_tls_bound = match &api_tls_listener {
            Some(listener) => Some(listener.local_addr().map_err(bind_error("api.tls_listen", unspecified))?),
            None => None,
        };
        let api_bound = match &api_listener {
            Some(listener) => listener.local_addr().map_err(bind_error("api.listen", unspecified))?,
            None => api_tls_bound.unwrap_or(unspecified),
        };
        let addrs = Addresses {
            api: api_bound,
            api_tls: api_tls_bound,
            rtsp_tls: rtsp.tls_addr(),
            playback: playback_bound,
            playback_tls: playback_tls_bound,
            rtsp: rtsp.local_addr(),
            rtmp: rtmp.as_ref().map(oxrtc_rtmp::RtmpServer::local_addr),
            webrtc: webrtc.local_addr(),
            profiling: profiling_listener.as_ref().map(|(_, addr)| *addr),
            metrics: metrics_listener.as_ref().map(|(_, addr)| *addr),
        };

        // The factories, now that the RTSP server's port and tokens exist.
        let rtsp_client = RtspClientConfig {
            loopback_ports: vec![addrs.rtsp.port()],
            transport: client_transport,
            udp: oxrtc_rtsp_client::UdpSettings {
                ports: config.rtsp.client.udp_ports,
                read_buffer_kib: config.rtsp.client.udp_read_buffer_kib,
                reorder_ms: config.rtsp.client.udp_reorder_ms,
                silence_ms: config.rtsp.client.udp_silence_ms,
                grace_ms: config.rtsp.client.udp_grace_ms,
            },
            bind: config.rtsp.client.bind,
            ..RtspClientConfig::default()
        };
        let ffmpeg_defaults = FfmpegConfig::default();
        let bin = ffmpeg_bin(config.ffmpeg.bin.as_deref(), ffmpeg_env);
        let confine = crate::confine::ffmpeg(&bin, config.ffmpeg.max_memory_mib).await;
        let access = oxrtc_ffmpeg::AccessPolicy {
            files: config.ffmpeg.allow_files.clone(),
            devices: config.ffmpeg.allow_devices.unwrap_or(false),
            screen: config.ffmpeg.allow_screen.unwrap_or(false),
            listen: config.ffmpeg.allow_listen.unwrap_or(false),
        };
        let ffmpeg = FfmpegConfig {
            bin,
            confine,
            templates: config.ffmpeg.templates.clone(),
            relay: listen::reachable(addrs.rtsp).to_string(),
            max_processes: config.ffmpeg.max_processes.unwrap_or(ffmpeg_defaults.max_processes),
            native_audio: config.ffmpeg.native_audio.unwrap_or(ffmpeg_defaults.native_audio),
            // What the file lets a source touch: nothing until it says so (F16 FFIN3).
            access: access.clone(),
            ..ffmpeg_defaults
        };
        let factory = Arc::new(
            FfmpegFactory::new(ffmpeg.clone(), Arc::new(ServerTarget(rtsp.publishers())))
                .with_audio_http(Arc::new(WavBodies(bodies))),
        );
        // The sounds played on a speaker count in the same process cap (F12C1).
        // What a request may play on a speaker is the file's `talk:` policy (F12C2).
        let talk = &config.talk;
        let policy = InputPolicy {
            media_dirs: talk.media_dirs.clone(),
            allow_urls: talk.allow_urls.unwrap_or(true),
            allow_private_urls: talk.allow_private_urls.unwrap_or(true),
            any_path: talk.go2rtc_input_policy.unwrap_or(false),
        };
        let speech = crate::speech::Speech::new(factory.clone(), &talk.tts).map_err(StartError::Config)?;
        let playback = crate::playback_backend::Playback {
            player: Arc::new(factory.audio_player()),
            policy,
            speech: Arc::new(speech),
        };
        // `GET /api/ffmpeg*`: the probes, under the file's access policy (F16 FFAPI1, FFAPI2).
        // The probe is the factory's own: `#hardware` and the route read one answer (F16 FFHW3).
        let probes = crate::ffmpeg_probes::Probes::new(factory.clone(), factory.hardware(), access);
        let set = rtsp_factory.set(Arc::new(RtspFactory::new(rtsp_client))) & ffmpeg_factory.set(factory);
        if !set {
            return Err(StartError::Config("source factories set twice".into()));
        }

        let live_paths = Arc::new(crate::paths_live::LivePaths::new(hub.clone(), config, &path_plan));
        let mut api = ApiState::new(hub.clone(), VERSION, auth)
            .with_rtsp_listen(config.rtsp.listen.clone())
            .with_permissions(config.api.permissions)
            .with_reported_version(config.api.reported_version)
            .with_web_ui(config.api.web_ui)
            .with_v3(config.api.v3)
            .with_mediamtx_routes(config.api.mediamtx_routes)
            // The table `/api/paths/config` reads and changes: the file's own, kept in memory
            // and applied to the hub at once (the settings of a stream that stays wait for PC4).
            .with_paths(live_paths.clone())
            .with_rtsp_to_web(config.api.rtsp_to_web)
            .with_webrtc(Arc::new(Answerer(webrtc.clone(), pull_servers)))
            .with_publisher(Arc::new(crate::backends_publish::Publishers(webrtc.clone(), ingest.clone())))
            .with_ingest(ingest.clone(), &config.api.ingest)
            .with_raw_video(Arc::new(RawY4m(Arc::new(RawVideo::new(ffmpeg.clone())))))
            .with_raw_limits(
                config.api.y4m_max_pixels.unwrap_or(oxrtc_core::raw_video::DEFAULT_MAX_PIXELS),
                config.api.y4m_max_fps.unwrap_or(oxrtc_core::raw_video::DEFAULT_FPS),
            )
            .with_snapshots(Arc::new(Snapshots(Arc::new(Stills::new(ffmpeg)))))
            .with_playback(Arc::new(playback))
            .with_ffmpeg(Arc::new(probes))
            .with_ws_origin(config.api.origin.clone())
            .with_frame_ancestors(config.api.frame_ancestors.clone())
            .with_base_path(&config.api.base_path)
            .with_trusted_proxies(config.api.trusted_proxies.clone())
            .with_hls_limits(config.hls.limits())
            .with_playback_limits(config.playback.limits())
            .with_timeouts(config.api.timeouts);
        if let Some(device) = &onvif_device {
            api = api.with_onvif(device.clone());
        }
        if let Some(path) = launch.config_path {
            api = api.with_config_path(path);
        }
        api = api.with_process(Arc::new(crate::diag::Process));
        api = crate::diag::apply(config, api, &cancel)?;
        api = crate::observe::apply(config, api, &hub, VERSION, launch.logs.clone())?;
        if let Some(logs) = launch.logs {
            api = api.with_logs(logs);
        }
        if let Some(commands) = launch.commands {
            api = api.with_commands(commands);
        }
        if !config.rtmp.listen.is_empty() {
            api = api.with_rtmp_listen(config.rtmp.listen.clone());
        }
        if let Some(view) = launch.effective {
            api = api.with_effective(view);
        }
        let reload = launch.reload.map(|ask| oxrtc_api::ReloadHandle::new(ask, config.app.reload_min_interval()));
        if let Some(handle) = &reload {
            api = api.with_reloader(handle.clone());
        }

        // The configured streams exist before the first request is served: a
        // client that sees `GET /api` answer can use them at once.
        live_paths.attach(&api, cancel.clone());
        let held = add_streams(&hub, config, &path_plan);
        if let Some(table) = &path_plan.table {
            hub.set_paths(table.clone());
        }
        add_pushes(&hub, config);
        let recording = crate::record::start(config, &hub)?;

        let tasks = TaskTracker::new();
        crate::gap::keep_holds(hub.clone(), api.clone(), always, &cancel, &tasks);
        tasks.spawn(oxrtc_core::tasks::track(
            "worker",
            "output memory",
            crate::memory::refresh(output_memory, cancel.child_token()),
        ));
        let token = cancel.child_token();
        tasks.spawn(oxrtc_core::tasks::track("listener", "rtsp", async move {
            if let Err(error) = rtsp.run(token).await {
                tracing::error!("rtsp: server stopped: {error}");
            }
        }));
        let router = oxrtc_api::router(api.clone());
        let limits = serve_limits(config);
        let edge = |tls| oxrtc_api::Edge { tls, trusted_proxies: config.api.trusted_proxies.clone() };
        let serve =
            |what: &'static str, binding: oxrtc_api::Binding, edge: oxrtc_api::Edge, guard: Option<Box<dyn Send>>| {
                let (router, token) = (router.clone(), cancel.child_token());
                tasks.spawn(oxrtc_core::tasks::track("listener", what, async move {
                    if let Err(error) = oxrtc_api::serve_on(binding, router, token, limits, edge).await {
                        tracing::error!("{what}: server stopped: {error}");
                    }
                    drop(guard);
                }));
            };
        if let Some(listener) = api_listener {
            serve("api", oxrtc_api::Binding::Tcp(listener), edge(None), None);
            tracing::info!(addr = %addrs.api, "api: listen");
        }
        if let Some(listener) = api_tls_listener {
            serve("api (https)", oxrtc_api::Binding::Tcp(listener), edge(api_tls), None);
            tracing::info!(addr = ?addrs.api_tls, "api: https listen");
        }
        #[cfg(unix)]
        if let Some((listener, guard)) = api_unix {
            serve("api (unix)", oxrtc_api::Binding::Unix(listener), edge(None), Some(Box::new(guard)));
            tracing::info!(path = ?config.api.unix_listen, "api: unix listen");
        }
        playback_listeners.serve(&api, config, limits, &cancel, &tasks);
        if let Some((listener, addr)) = profiling_listener {
            crate::diag::serve(listener, &api, cancel.child_token(), &tasks);
            tracing::info!(%addr, "profiling: listen");
        }
        if let Some((listener, addr)) = metrics_listener {
            crate::observe::serve(listener, &api, cancel.child_token(), &tasks);
            tracing::info!(%addr, "metrics: listen");
        }
        if let (Some((listener, addr)), Some(device)) = (onvif_listener, &onvif_device) {
            crate::onvif_device::serve(listener, device.clone(), cancel.child_token(), &tasks);
            tracing::info!(%addr, "onvif: listen");
        }
        tracing::info!(addr = %addrs.rtsp, "rtsp: listen");
        if let Some(server) = rtmp {
            crate::rtmp::serve(server, cancel.child_token(), &tasks);
        }
        // go2rtc's `preload:`: the streams held from the start, once the API
        // that answers for them is served.
        // The `paths:` entries that hold their source (`sourceOnDemand: no`)
        // join them: one mechanism holds a stream from the start.
        let preloads: Vec<(String, String)> = config.preload.iter().cloned().chain(held).collect();
        if !preloads.is_empty() {
            tracing::info!(
                preload = config.preload.len(),
                held = preloads.len() - config.preload.len(),
                "preload: configured"
            );
            api.hold_preloads(preloads, &cancel);
        }
        if let Some(addr) = addrs.rtsp_tls {
            tracing::info!(%addr, "rtsp: rtsps listen");
        }
        // The WebRTC server logs its own "webrtc listening" line.

        let onvif = onvif_device.map(|device| crate::onvif_device::Guard::new(device, config));
        Ok(Self { hub, api, webrtc, peers, cancel, tasks, addrs, reload, recording, onvif })
    }

    /// The bound addresses.
    pub fn addresses(&self) -> Addresses {
        self.addrs
    }

    /// Where reports are kept for `GET /api/reload`: what the reload task
    /// records into. `None` when the launch had no reload channel.
    pub fn reload_handle(&self) -> Option<oxrtc_api::ReloadHandle> {
        self.reload.clone()
    }

    /// What the reload component of the API's own settings applies a new
    /// `api:` section through (F22RL3).
    pub fn api_settings(&self) -> oxrtc_api::SettingsHandle {
        self.api.settings_handle()
    }

    /// The served ONVIF device's credential, as a reload moves it.
    pub(crate) fn onvif_guard(&self) -> Option<crate::onvif_device::Guard> {
        self.onvif.clone()
    }

    /// The connector of pulled WebRTC sessions, for the factories of the
    /// sources that read over WebRTC.
    pub fn peers(&self) -> Arc<dyn oxrtc_core::PeerConnector> {
        self.peers.clone()
    }

    /// What the recorders announce, when `record:` is enabled.
    pub fn record_events(&self) -> Option<oxrtc_record::Events> {
        self.recording.as_ref().map(|recording| recording.events.clone())
    }

    /// The recorders' manager, when `record:` is enabled.
    pub fn recorders(&self) -> Option<Arc<oxrtc_record::Manager>> {
        self.recording.as_ref().map(|recording| recording.manager.clone())
    }

    /// The hub (for tests and diagnostics).
    pub fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }

    /// Stops everything: cancels the root token, releases the preloads,
    /// closes every stream, and waits at most [`SHUTDOWN_DEADLINE`] for the
    /// servers' tasks, the WebRTC server's own included, and for the WebRTC
    /// server to have no holder left but this one: its UDP port is bound
    /// until then. Returns whether all of it ended in time.
    pub async fn shutdown(self) -> bool {
        let Self { hub, api, webrtc, peers: _, cancel, tasks, addrs: _, reload: _, recording, onvif: _ } = self;
        let deadline = tokio::time::Instant::now() + SHUTDOWN_DEADLINE;
        cancel.cancel();
        // The segments being written are closed first, with their durations
        // written, while the streams they read still exist.
        if let Some(recording) = recording
            && tokio::time::timeout_at(deadline, recording.manager.shutdown()).await.is_err()
        {
            tracing::warn!("record: segments still being closed {SHUTDOWN_DEADLINE:?} after shutdown");
        }
        api.release_preloads();
        hub.shutdown();
        webrtc.shutdown();
        tasks.close();
        let left = || deadline.saturating_duration_since(tokio::time::Instant::now());
        let ended = tokio::time::timeout(left(), tasks.wait()).await.is_ok();
        // The API's state holds the WebRTC server (it answers `POST
        // /api/webrtc`): this handle on it, and every API connection still
        // being served - one whose request is in flight past the API's own
        // grace, and for an instant one that has just ended.
        drop(api);
        let in_time = ended && released(&webrtc, left()).await && webrtc.stopped(left()).await;
        if !in_time {
            tracing::warn!("tasks still running {SHUTDOWN_DEADLINE:?} after shutdown; exiting anyway");
        }
        in_time
    }
}

/// The source of a stream's H.264 transcode (D57, CDC5): go2rtc's `h264`
/// template, x264 given threads by the camera's picture size, which its
/// parameters say. `None` for a codec the RTSP relay FFmpeg reads does not
/// serve yet: a transcode of it would open a stream with no picture, so none
/// is made and the reader gets what it got before.
pub fn h264_transcode_source(stream: &str, camera: Option<&oxrtc_core::TrackInfo>) -> Option<String> {
    if camera.is_some_and(|t| oxrtc_rtsp_server::carries(t.codec) != oxrtc_core::Carry::Yes) {
        return None;
    }
    let size = camera.and_then(|t| oxrtc_mp4::picture_size(t).or_else(|| oxrtc_codec::picture::size(t)));
    Some(oxrtc_ffmpeg::h264_transcode_source(stream, size))
}

/// Waits, `limit` at most, until `held` has no holder but the caller's.
async fn released<T>(held: &Arc<T>, limit: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + limit;
    while Arc::strong_count(held) > 1 {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    true
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
