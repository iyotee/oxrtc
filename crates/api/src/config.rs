//! The configuration file: the subset of go2rtc's YAML that openIVR writes.
//!
//! The file holds camera credentials: it is read, never written back, and the
//! [`Debug`] form of every type here hides passwords, tokens, ICE credentials
//! and the user information of stream sources.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use thiserror::Error;

mod always;
mod always_keys;
mod app;
mod check;
mod edge;
mod expand;
mod expand_yaml;
mod filters;
mod hass;
mod hls;
mod hooks;
mod ingest;
pub mod key_paths;
pub mod keys;
mod layers;
mod log_section;
mod metrics;
mod onvif;
mod origins;
mod output_memory;
pub mod overrides;
mod overrides_paths;
mod overrides_value;
mod own_auth;
mod paths;
mod paths_keys;
mod paths_rules;
mod paths_value;
mod permissions;
mod playback;
mod preload;
mod print;
mod profiling;
mod provenance;
mod publish;
mod record;
mod rtmp;
mod rtsp_client;
mod rtsp_publish;
pub mod schema;
mod schema_kind;
mod schema_paths;
mod secrets;
mod sources;
mod talk;
mod talk_tts;
mod timeouts;
mod transports;
mod vendors;
mod view;
mod yaml;

pub use always::{
    ALWAYS_KEYS, AlwaysEntry, AlwaysOptions, AlwaysSection, LoadedAlways, MAX_ENTRIES as MAX_ALWAYS_ENTRIES, Selector,
};
pub use app::{
    APP_KEYS, AppSection, DEFAULT_RELOAD_MIN_INTERVAL_MS, DEFAULT_WATCH, DEFAULT_WATCH_POLL_MS,
    DEFAULT_WATCH_SETTLE_MS, MAX_WATCH_POLL_MS, MAX_WATCH_SETTLE_MS, MIN_WATCH_POLL_MS,
};
pub use check::{validate, validate_file};
pub use edge::{MAX_BASE_PATH_BYTES, TlsSettings, normalize_base_path};
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) use expand::expression_at;
pub use expand::{Context as ExpandContext, Expanded, MAX_EXPANDED_BYTES, MAX_EXPRESSIONS, expand};
pub use filters::{FILTER_KEYS, MAX_FILTER_ENTRIES, MAX_INTERFACE_NAME, WebRtcFilters};
pub use hass::{
    HASS_KEYS, HASS_MODES, HassSection, MAX_HASS_CONNECTIONS, MAX_HASS_ENTITIES, MAX_HASS_MESSAGE_MIB,
    MAX_HASS_REFRESH_S, MAX_HASS_SESSIONS, MAX_HASS_TIMEOUT_MS,
};
pub use hls::{
    HLS_KEYS, HlsSection, MAX_HLS_IDLE_SECONDS, MAX_HLS_PART_MS, MAX_HLS_SEGMENT_COUNT, MAX_HLS_SEGMENT_MS,
    MAX_HLS_WAIT_SECONDS, MIN_HLS_PART_MS, MIN_HLS_SEGMENT_COUNT, MIN_HLS_SEGMENT_MS,
};
pub use hooks::HOOKS_KEYS;
pub use ingest::{
    DEFAULT_MAX_INGESTS, DEFAULT_MAX_MBIT, DEFAULT_MAX_PER_IP, IngestSettings, MAX_MAX_INGESTS, MAX_MAX_MBIT,
    MAX_MAX_PER_IP,
};
pub use layers::{
    Layer, LoadedTree, MAX_LAYERS, MAX_SET_DEPTH, is_strict_warning, load_layers, load_layers_tree,
    load_layers_tree_with,
};
pub use log_section::{
    DEFAULT_LOG_FILE_KEEP, LOG_RESERVED_KEYS, LogSection, MAX_LOG_DESTINATIONS, MAX_LOG_FILE_KEEP, MAX_LOG_FILE_MIB,
    MAX_LOG_MODULE_BYTES, MAX_LOG_MODULES,
};
pub use metrics::{DEFAULT_CACHE_MS, DEFAULT_MAX_SERIES, MAX_CACHE_MS, MAX_SERIES, METRICS_KEYS, MetricsSection};
pub use onvif::{MAX_ONVIF_SCOPES, MAX_ONVIF_TEXT, ONVIF_KEYS, OnvifSection};
pub use output_memory::OutputMemory;
pub use paths::{
    MAX_PATH_ENTRIES, MAX_PATH_NAME_BYTES, NameKind, PathPartial, PathsSection, builtin as path_builtin,
    check_path_name, effective as path_effective, name_kind,
};
pub use paths_keys::{
    Deprecated, Family, KEYS as PATH_KEYS, KeySpec, Kind, closest as closest_path_key, spec as path_key,
};
pub use paths_rules::check as check_paths;
pub use paths_value::{MAX_FORWARDS, MAX_SOURCES, MAX_TRACKS, PathValue, REDACTED, parse_value as parse_path_value};
pub use permissions::{PERMISSION_KEYS, Permissions, ReportedVersion};
pub use playback::{MAX_PLAYBACK_DURATION_SECONDS, MAX_PLAYBACK_ENTRIES, PlaybackSection};
pub use preload::{MAX_PRELOAD_NAME, MAX_PRELOAD_QUERY, MAX_PRELOADS};
pub use print::{Effective, MASK, Origin, refuse_masks};
pub use profiling::{
    DEFAULT_PROFILE_HZ, MAX_PROFILE_HZ, MAX_PROFILE_SECONDS, PROFILING_KEYS, ProfilingSection, SamplerKind,
};
pub use provenance::Provenance;
pub use publish::PublishSection;
pub use rtmp::{MAX_MESSAGE_MIB, RtmpSection};
pub use rtsp_client::{
    DEFAULT_UDP_PORTS, DEFAULT_UDP_READ_BUFFER_KIB, DEFAULT_UDP_REORDER_MS, MAX_UDP_READ_BUFFER_KIB,
    MAX_UDP_REORDER_MS, RTSP_CLIENT_TRANSPORTS, RtspClientSection,
};
pub use rtsp_publish::{MAX_PUBLISHERS, RtspPublish};
/// The merged document a reload compares by key path ([`LoadedTree::tree`]).
pub use serde_norway::Value as Tree;
pub use sources::{SOURCES_KEYS, SourcesSection};
pub use talk_tts::{TTS_KEYS, TtsChoice, TtsSection};
pub use talk::{
    DEFAULT_TALK_PER_IP, MAX_TALK_LEAD_MS, MAX_TALK_LINES, MAX_TALK_PER_IP, MAX_TALK_QUEUE_KIB, MAX_TALK_QUEUE_MS,
    MAX_TALK_SECONDS, MAX_TALK_VOLUME_PERCENT, TALK_KEYS, TalkSection,
};
pub use timeouts::{
    ApiTimeouts, MAX_HEAD_TIMEOUT_SECONDS, MAX_IDLE_TIMEOUT_SECONDS, MAX_PKT_SIZE, MAX_REQUEST_TIMEOUT_SECONDS,
    MAX_RTSP_TIMEOUT_SECONDS, MAX_SLOW_TIMEOUT_SECONDS, MAX_UDP_BUFFER_KIB, MAX_UDP_MAX_PAYLOAD,
    MIN_IDLE_TIMEOUT_SECONDS, MIN_PKT_SIZE, MIN_SLOW_TIMEOUT_SECONDS, MIN_UDP_MAX_PAYLOAD,
};
pub use transports::{RtspTransport, RtspTransports};
pub use vendors::{VENDOR_SECTIONS, VendorConfig, VendorsSection};
pub use view::EffectiveView;

/// Largest configuration file accepted.
pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;

/// Default `api.listen`.
pub const DEFAULT_API_LISTEN: &str = "127.0.0.1:1984";
/// Default `rtsp.listen`.
pub const DEFAULT_RTSP_LISTEN: &str = "127.0.0.1:8554";
/// Default `webrtc.listen`.
pub const DEFAULT_WEBRTC_LISTEN: &str = ":8555";
/// Default `log.level`.
pub const DEFAULT_LOG_LEVEL: &str = "info";
/// Largest value of a size key in MiB (`*_mib`, oxrtc only).
pub const MAX_MIB: usize = 4096;
/// Largest value of a duration key in seconds (`*_seconds`, oxrtc only).
pub const MAX_SECONDS: usize = 3600;
/// Largest `webrtc.sound_lag_ms`: the most the owner's answer of 2026-11-19
/// allows (D30; the WebRTC server's own bound - the binary's tests hold the
/// two together).
pub const MAX_SOUND_LAG_MS: u64 = 40;
/// Largest `webrtc.stall_hold_ms`: the most the owner's answer of 2026-12-01
/// allows a picture to be held for a source's late keyframes (D70; the WebRTC
/// server's own bound - the binary's tests hold the two together).
pub const MAX_STALL_HOLD_MS: u64 = 500;

/// Why a configuration cannot be used.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// The file could not be read.
    #[error("cannot read {path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// What failed.
        source: std::io::Error,
    },
    /// The file is larger than [`MAX_CONFIG_BYTES`].
    #[error("configuration larger than {limit} bytes")]
    TooLarge {
        /// The limit.
        limit: usize,
    },
    /// The text is not valid YAML.
    #[error("invalid YAML: {0}")]
    Yaml(String),
    /// A key holds a value of the wrong shape.
    #[error("invalid configuration: {0}")]
    Invalid(String),
    /// No credential is configured and the unauthenticated API was not asked for.
    #[error(
        "the API needs api.username/api.password or api.token (or api.allow_unauthenticated: true, \
         which leaves every local process in control of the server)"
    )]
    NoAuth,
}

/// The whole file.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Config {
    /// `api:`.
    pub api: ApiConfig,
    /// `rtsp:`.
    pub rtsp: RtspSection,
    /// `webrtc:`.
    pub webrtc: WebRtcSection,
    /// `rtmp:` (go2rtc's, extended; SRV3, D243): the RTMP listener, off until an address is given.
    pub rtmp: RtmpSection,
    /// `streams:`, in file order: name and sources.
    pub streams: Vec<(String, Vec<String>)>,
    /// `preload:` (go2rtc's), in file order: the stream and the query that
    /// says which tracks are held from the start (empty: all).
    pub preload: Vec<(String, String)>,
    /// `publish:` (go2rtc's): where the streams are pushed (D87).
    pub publish: PublishSection,
    /// `ffmpeg:`.
    pub ffmpeg: FfmpegSection,
    /// `hls:` (oxrtc only, D47).
    pub hls: HlsSection,
    /// `record:` (oxrtc only, F19): which streams are recorded to disk, and how.
    pub record: oxrtc_record::RecordSection,
    /// `talk:` (oxrtc only, D66).
    pub talk: TalkSection,
    /// `onvif:` (oxrtc only, F18, D199).
    pub onvif: OnvifSection,
    /// `always_available:` (oxrtc only, F24): which streams show a slate while their source is away.
    pub always_available: AlwaysSection,
    /// `hooks:` (oxrtc only, F23): the events sent to web addresses.
    pub hooks: oxrtc_hooks::section::HooksConfig,
    /// `hass:` (go2rtc's key, extended): the Home Assistant instance of the `hass:` sources.
    pub hass: HassSection,
    /// `sources:` (oxrtc only): the sockets of the sources that listen.
    pub sources: SourcesSection,
    /// `playback:` (F19): the recordings' listener and routes.
    pub playback: PlaybackSection,
    /// `vendors:` (oxrtc only, D89): a cloud vendor's API base URL, by name
    /// (C-ENDPOINT).
    pub vendors: VendorsSection,
    /// `log:`.
    pub log: LogSection,
    /// `profiling:` (oxrtc only, D152): the `/debug/pprof` routes.
    pub profiling: ProfilingSection,
    /// `metrics:` (oxrtc only, D166): the Prometheus page.
    pub metrics: MetricsSection,
    /// `app:` (oxrtc only): the process and its configuration.
    pub app: AppSection,
    /// `paths:` and `pathDefaults:` (MediaMTX's notation, plan N-PATHS-REGEX).
    pub paths: PathsSection,
}

/// `api:`.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiConfig {
    /// Address of the HTTP API.
    pub listen: String,
    /// HTTP Basic user name.
    pub username: Option<String>,
    /// HTTP Basic password.
    pub password: Option<String>,
    /// Bearer token.
    pub token: Option<String>,
    /// Explicit opt-in to an API without authentication.
    pub allow_unauthenticated: bool,
    /// `api.max_connections` (oxrtc only, D83): connections held at once,
    /// every address together; `None` is the server's default.
    pub max_connections: Option<usize>,
    /// `api.max_connections_per_ip` (oxrtc only): connections one peer
    /// address keeps open at once; `None` is the server's default.
    pub max_connections_per_ip: Option<usize>,
    /// `api.y4m_max_pixels` (oxrtc only, F16 FFRAW3): the most pixels in a
    /// picture of `stream.y4m`; `None` is 1920x1080.
    pub y4m_max_pixels: Option<u64>,
    /// `api.y4m_max_fps` (oxrtc only, F16 FFRAW3): the most pictures a second
    /// of `stream.y4m`, and its default rate; `None` is 15.
    pub y4m_max_fps: Option<u32>,
    /// `api.origin` (go2rtc's, a list as MediaMTX's `apiAllowOrigins`,
    /// D59): which browser pages may open `/api/ws`, change the server and
    /// read the API from another origin. Empty or absent, a page of the
    /// request's own `Host` (of that host on any port when the `Host` names
    /// none); `*`, any page; an origin or a list of them, those pages
    /// besides; anything else, a page of exactly the request's `Host`.
    pub origin: crate::OriginPolicy,
    /// `api.frame_ancestors` (oxrtc only, D59): which sites may frame the
    /// web interface's pages; this server's own by default.
    pub frame_ancestors: crate::Framing,
    /// The streams' own limits (oxrtc only, D16): the hub the API manages.
    pub streams: StreamLimits,
    /// `api.output_memory` (oxrtc only, D45): the memory budget of every
    /// reader that writes over HTTP or a WebSocket; `None` is one eighth of
    /// what is available to the process.
    pub output_memory: Option<OutputMemory>,
    /// `api.allow_*` (oxrtc only, D48): the routes that change the server.
    pub permissions: Permissions,
    /// `api.reported_version` (oxrtc only, D48): what `GET /api`'s `version` says.
    pub reported_version: ReportedVersion,
    /// `api.web_ui` (oxrtc only, D50, default `true`): whether the web
    /// interface's pages are served (go2rtc serves its own always).
    pub web_ui: bool,
    /// `api.v3` (oxrtc only, F21C3, default `true`): whether MediaMTX's control
    /// API is served under `/v3` on the API's listener.
    pub v3: bool,
    /// `api.mediamtx_routes` (oxrtc only, F11 WHIPR3, default `true`): whether
    /// MediaMTX's WebRTC URL layout (`/<name>/whip`, `/whep`, `/publish`, the
    /// player page) is served.
    pub mediamtx_routes: bool,
    /// `api.head_timeout_seconds`, `idle_timeout_seconds`,
    /// `request_timeout_seconds` and `slow_request_timeout_seconds` (oxrtc
    /// only): the deadlines the API held as constants until 0.3.0.
    pub timeouts: ApiTimeouts,
    /// `api.tls_listen`, `tls_cert`, `tls_key` (go2rtc's, D62): HTTPS.
    pub tls: TlsSettings,
    /// `api.unix_listen` (go2rtc's, D62): a Unix socket (not on Windows).
    pub unix_listen: Option<String>,
    /// `api.base_path` (go2rtc's, D62): every route and page under this
    /// prefix, none outside it; empty for none.
    pub base_path: String,
    /// `api.trusted_proxies` (MediaMTX's `apiTrustedProxies`, D62): the
    /// peers whose `X-Forwarded-For` names the client behind them.
    pub trusted_proxies: oxrtc_net::TrustedProxies,
    /// `api.rtsp_to_web`, `rtsp_to_web_max`, `rtsp_to_web_idle_s` (HASSHM1):
    /// the RTSPtoWeb routes, the streams they may make, how long one is kept
    /// with no viewer.
    pub rtsp_to_web: crate::RtspToWebSettings,
    /// `api.ingest_max_mbit`, `max_ingests`, `max_ingests_per_ip` (F14
    /// TSOUT3): the bounds of the senders that push into a stream over HTTP.
    pub ingest: IngestSettings,
}

/// The streams' limits, in `api:` (D16); `None` is the hub's default
/// (`oxrtc_core::Limits`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StreamLimits {
    /// `api.max_streams`: streams at once.
    pub max_streams: Option<usize>,
    /// `api.max_consumers_per_stream`: viewers, readers and preloads of one stream.
    pub max_consumers_per_stream: Option<usize>,
    /// `api.max_frame_mib`: the largest frame a source may publish, in MiB.
    pub max_frame_mib: Option<usize>,
    /// `api.gop_cache_mib`: the group of pictures kept per source, in MiB.
    pub gop_cache_mib: Option<usize>,
    /// `api.idle_grace_ms`: how long a source with no consumer left keeps
    /// running (a camera's session), in milliseconds.
    pub idle_grace_ms: Option<u64>,
    /// `api.transcode_idle_grace_ms`: the same for an `ffmpeg:` source that
    /// encodes; one that only copies keeps `idle_grace_ms` (D36).
    pub transcode_idle_grace_ms: Option<u64>,
    /// `api.max_dynamic_streams`: streams a `paths:` pattern may create from
    /// clients' requests at once (N-PATHS-REGEX PF2); `None` is
    /// [`DEFAULT_MAX_DYNAMIC_STREAMS`], and `Some(0)` serves no name the file
    /// does not write.
    pub max_dynamic_streams: Option<usize>,
}

/// The streams `paths:` patterns may create at once when
/// `api.max_dynamic_streams` is not given.
pub const DEFAULT_MAX_DYNAMIC_STREAMS: usize = 256;
/// The most `api.max_dynamic_streams` takes.
pub const MAX_DYNAMIC_STREAMS: usize = 65536;

impl StreamLimits {
    /// `api.max_dynamic_streams` with its default applied.
    pub fn dynamic_streams(&self) -> usize {
        self.max_dynamic_streams.unwrap_or(DEFAULT_MAX_DYNAMIC_STREAMS)
    }
}

/// A consumer queue's budget (oxrtc only, D15): `rtsp.queue_*` for the RTSP
/// server's readers, `webrtc.queue_*` for live consumers. `None` is the
/// hub's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QueueLimits {
    /// `*.queue_max_mib`: bytes one consumer's queue holds, in MiB.
    pub max_mib: Option<usize>,
    /// `*.queue_max_seconds`: how long its oldest item may wait.
    pub max_seconds: Option<usize>,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            listen: DEFAULT_API_LISTEN.to_owned(),
            username: None,
            password: None,
            token: None,
            allow_unauthenticated: false,
            max_connections: None,
            max_connections_per_ip: None,
            y4m_max_pixels: None,
            y4m_max_fps: None,
            origin: crate::OriginPolicy::SameHost,
            frame_ancestors: crate::Framing::SelfOnly,
            streams: StreamLimits::default(),
            output_memory: None,
            permissions: Permissions::default(),
            reported_version: ReportedVersion::default(),
            web_ui: true,
            v3: true,
            mediamtx_routes: true,
            timeouts: ApiTimeouts::default(),
            tls: TlsSettings::default(),
            unix_listen: None,
            base_path: String::new(),
            trusted_proxies: oxrtc_net::TrustedProxies::default(),
            rtsp_to_web: crate::RtspToWebSettings::default(),
            ingest: IngestSettings::default(),
        }
    }
}

/// Longest `rtsp.username` or `rtsp.password`, in bytes: both ride in one
/// `Authorization` header the server reads up to 1,024 bytes of.
pub const MAX_RTSP_CREDENTIAL_BYTES: usize = 256;

/// `rtsp:`.
#[derive(Clone, PartialEq, Eq)]
pub struct RtspSection {
    /// Address of the RTSP server.
    pub listen: String,
    /// `rtsp.username`: with `password`, what every RTSP reader must give
    /// (Digest or Basic). Both or neither.
    pub username: Option<String>,
    /// `rtsp.password`.
    pub password: Option<String>,
    /// `rtsp.local_auth` (oxrtc only, default `true`): whether a reader on
    /// loopback must give it too. `false` lets loopback in unchecked, which is
    /// what go2rtc 1.9.15 does (D24).
    pub local_auth: bool,
    /// `rtsp.allow_talk` (oxrtc only, default `true`, F12D2): whether a client
    /// that asks for ONVIF's back channel (`Require:
    /// www.onvif.org/ver20/backchannel`, or go2rtc's `?backchannel=1`) is
    /// offered the stream's speakers and may talk to them.
    pub allow_talk: bool,
    /// `rtsp.max_connections` (oxrtc only, D83): connections held at once,
    /// every address together; `None` is the server's default.
    pub max_connections: Option<usize>,
    /// `rtsp.max_connections_per_ip` (oxrtc only): connections one peer
    /// address holds at once; `None` is the server's default.
    pub max_connections_per_ip: Option<usize>,
    /// `rtsp.queue_max_mib` / `rtsp.queue_max_seconds` (oxrtc only): the
    /// budget of an RTSP reader's queue (a recorder, D15).
    pub queue: QueueLimits,
    /// `rtsp.request_timeout_seconds` (oxrtc only): how long one message may
    /// take to arrive, from its first byte (10).
    pub request_timeout_seconds: Option<usize>,
    /// `rtsp.session_timeout_seconds` (oxrtc only): a connection that sends
    /// nothing for this long is closed (60).
    pub session_timeout_seconds: Option<usize>,
    /// `rtsp.setup_play_timeout_seconds` (oxrtc only): the longest between
    /// `SETUP` and `PLAY` (5).
    pub setup_play_timeout_seconds: Option<usize>,
    /// `rtsp.pkt_size` (go2rtc's key): the largest RTP payload a reader's
    /// packets carry (1200).
    pub pkt_size: Option<usize>,
    /// `rtsp.udp_listen` (MediaMTX's `rtpAddress`, F13S2): where the shared
    /// UDP pair listens (RTP; RTCP is the next port). Unset: no UDP.
    pub udp_listen: Option<String>,
    /// `rtsp.udp_max_payload` (MediaMTX's `udpMaxPayloadSize`): the largest
    /// datagram sent, 1472.
    pub udp_max_payload: Option<usize>,
    /// `rtsp.udp_buffer_kib` (oxrtc only): the sockets' buffers, 512.
    pub udp_buffer_kib: Option<usize>,
    /// `rtsp.tls_listen`, `tls_cert`, `tls_key` (MediaMTX's
    /// `rtspsAddress`, D62): RTSPS.
    pub tls: TlsSettings,
    /// `rtsp.trusted_proxies` (MediaMTX's `rtspTrustedProxies`, D62): the
    /// peers that write a PROXY protocol header naming the client first.
    pub trusted_proxies: oxrtc_net::TrustedProxies,
    /// `rtsp.transports` (MediaMTX's `rtspTransports`, D78): how a session's
    /// media may travel; the first offer of a client's `Transport` header
    /// that this lists is taken, `461` when none is. Default `[tcp]`.
    pub transports: RtspTransports,
    /// `rtsp.client:` (oxrtc only, F13C1): what a camera source does when
    /// its URL says nothing.
    pub client: RtspClientSection,
    /// `rtsp.publish`, `publish_username`, `publish_password`,
    /// `max_publishers`, `max_publishers_per_ip`, `override_publisher`
    /// (F13P2, D182): who may publish into a stream by its name.
    pub publish: RtspPublish,
}

impl Default for RtspSection {
    fn default() -> Self {
        Self {
            listen: DEFAULT_RTSP_LISTEN.to_owned(),
            username: None,
            password: None,
            local_auth: true,
            allow_talk: true,
            max_connections: None,
            max_connections_per_ip: None,
            queue: QueueLimits::default(),
            request_timeout_seconds: None,
            session_timeout_seconds: None,
            setup_play_timeout_seconds: None,
            pkt_size: None,
            udp_listen: None,
            udp_max_payload: None,
            udp_buffer_kib: None,
            tls: TlsSettings::default(),
            trusted_proxies: oxrtc_net::TrustedProxies::default(),
            transports: RtspTransports::default(),
            client: RtspClientSection::default(),
            publish: RtspPublish::default(),
        }
    }
}

impl fmt::Debug for RtspSection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RtspSection")
            .field("listen", &self.listen)
            .field("username", &self.username)
            .field("password", &secret(&self.password))
            .field("local_auth", &self.local_auth)
            .field("allow_talk", &self.allow_talk)
            .field("max_connections", &self.max_connections)
            .field("max_connections_per_ip", &self.max_connections_per_ip)
            .field("queue", &self.queue)
            .field("request_timeout_seconds", &self.request_timeout_seconds)
            .field("session_timeout_seconds", &self.session_timeout_seconds)
            .field("setup_play_timeout_seconds", &self.setup_play_timeout_seconds)
            .field("pkt_size", &self.pkt_size)
            .field("udp_listen", &self.udp_listen)
            .field("udp_max_payload", &self.udp_max_payload)
            .field("udp_buffer_kib", &self.udp_buffer_kib)
            .field("tls", &self.tls)
            .field("trusted_proxies", &self.trusted_proxies)
            .field("transports", &self.transports)
            .field("client", &self.client)
            .field("publish", &self.publish)
            .finish()
    }
}

/// `webrtc:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebRtcSection {
    /// The UDP (and TCP) address of WebRTC media.
    pub listen: String,
    /// Extra host candidates, with or without `:port`.
    pub candidates: Vec<String>,
    /// `webrtc.filters` (go2rtc's): which addresses are advertised.
    pub filters: WebRtcFilters,
    /// STUN/TURN servers: the server-reflexive and relayed candidates a
    /// viewer outside the LAN needs (`oxrtc_webrtc::IceServer`).
    pub ice_servers: Vec<IceServer>,
    /// `webrtc.max_sessions` (oxrtc only): WebRTC sessions at once, from every
    /// caller together; `None` is the server's default.
    pub max_sessions: Option<usize>,
    /// `webrtc.max_sessions_per_ip` (oxrtc only): WebRTC sessions requested
    /// from one address at once; `None` is the server's default.
    pub max_sessions_per_ip: Option<usize>,
    /// `webrtc.max_pull_sessions` (oxrtc only): WebRTC sessions this server
    /// opens as a client at once, from every pulled source together (a WHEP
    /// or a vendor camera read over WebRTC); `None` is the engine's default
    /// (16).
    pub max_pull_sessions: Option<usize>,
    /// `webrtc.pull_stun_timeout_ms` (oxrtc only): how long a pulled
    /// session waits for a server-reflexive candidate before it sends its
    /// offer regardless; `None` is the engine's default (5000, MediaMTX's
    /// `whepSTUNGatherTimeout`). A source's `#stun_timeout=` overrides it.
    pub pull_stun_timeout_ms: Option<u64>,
    /// `webrtc.pull_handshake_timeout_ms` (oxrtc only): how long ICE and DTLS
    /// of a pulled session may take once signalling is done; `None` is 10000
    /// (MediaMTX's `whepHandshakeTimeout`). A source's `#handshake_timeout=`
    /// overrides it.
    pub pull_handshake_timeout_ms: Option<u64>,
    /// `webrtc.pull_tcp_after_ms` (oxrtc only): how long UDP may try before a
    /// pulled session connects to the peer's ICE-TCP candidates too; `None`
    /// is 2000.
    pub pull_tcp_after_ms: Option<u64>,
    /// `webrtc.pull_tracks_timeout_ms` (oxrtc only): how long a pulled session
    /// waits for its tracks; `None` is 2000 (MediaMTX's
    /// `whepTrackGatherTimeout`). A source's `#tracks_timeout=` overrides it.
    pub pull_tracks_timeout_ms: Option<u64>,
    /// `webrtc.pull_interfaces`, `pull_ips`, `pull_networks`, `pull_loopback`,
    /// `pull_udp_ports` (oxrtc only, F29 WP3): go2rtc's filter vocabulary for
    /// the sockets of a pulled session, kept in the shape of `filters` (its
    /// `candidates` is never set here). Empty filters nothing.
    pub pull_filters: WebRtcFilters,
    /// `webrtc.max_publishers` (oxrtc only): publishers (WHIP) at once, counted
    /// apart from the viewers; `None` is the server's default (16).
    pub max_publishers: Option<usize>,
    /// `webrtc.max_publishers_per_ip` (oxrtc only): publishers one address
    /// holds at once; `None` is 8.
    pub max_publishers_per_ip: Option<usize>,
    /// `webrtc.publish_max_mbps` (oxrtc only): megabits a second one publisher
    /// may send, 0 for no limit; `None` is 60.
    pub publish_max_mbps: Option<u32>,
    /// `webrtc.track_gather_timeout_ms` (oxrtc only): how long a publisher's
    /// track list waits for its other lines; `None` is 3000.
    pub track_gather_timeout_ms: Option<u64>,
    /// `webrtc.handshake_timeout_ms` (oxrtc only): how long ICE and DTLS of a
    /// publisher's session may take; `None` is 10000.
    pub handshake_timeout_ms: Option<u64>,
    /// `webrtc.queue_max_mib` / `webrtc.queue_max_seconds` (oxrtc only): the
    /// budget of a live consumer's queue - a WebRTC viewer, and the API's
    /// stills and preloads, of the same class (D15).
    pub queue: QueueLimits,
    /// `webrtc.lip_sync` (oxrtc only): `true` (the default) lets the browser
    /// hold the picture for the sound, as go2rtc and MediaMTX do; `false`
    /// asks it to show each picture as soon as it can (the `playout-delay`
    /// header extension, D30), the sound then trailing by its own buffer.
    pub lip_sync: bool,
    /// `webrtc.max_sound_late_ms` (oxrtc only): sound further behind its
    /// stream's clock than this is not sent to a viewer (what a stalled
    /// camera delivers at once when it comes back); `0` sends all of it;
    /// `None` is the server's default.
    pub max_sound_late_ms: Option<u64>,
    /// `webrtc.sound_lag_ms` (oxrtc only): with lip sync on, how many
    /// milliseconds later than the picture that arrived with it the sound is
    /// dated, so that the browser shows the picture it holds for the sound
    /// that much sooner (D30); `0` dates both when they arrived; `None` is
    /// the server's default.
    pub sound_lag_ms: Option<u64>,
    /// `webrtc.stall_hold_ms` (oxrtc only): the most a viewer's picture is
    /// held, by the `playout-delay` header extension, while its source's
    /// keyframes come more than 300 ms late (D70); `0` never holds one;
    /// `None` is the server's default (500).
    pub stall_hold_ms: Option<u64>,
    /// `webrtc.allow_microphone` (oxrtc only): `true` (the default) lets a
    /// page's microphone line be answered when the stream has a speaker it can
    /// reach; `false` refuses the line with a reason, whatever the speaker.
    pub allow_microphone: bool,
}

impl Default for WebRtcSection {
    fn default() -> Self {
        Self {
            listen: DEFAULT_WEBRTC_LISTEN.to_owned(),
            candidates: Vec::new(),
            filters: WebRtcFilters::default(),
            ice_servers: Vec::new(),
            max_sessions: None,
            max_sessions_per_ip: None,
            max_pull_sessions: None,
            pull_stun_timeout_ms: None,
            pull_handshake_timeout_ms: None,
            pull_tcp_after_ms: None,
            pull_tracks_timeout_ms: None,
            pull_filters: WebRtcFilters::default(),
            max_publishers: None,
            max_publishers_per_ip: None,
            publish_max_mbps: None,
            track_gather_timeout_ms: None,
            handshake_timeout_ms: None,
            queue: QueueLimits::default(),
            lip_sync: true,
            max_sound_late_ms: None,
            sound_lag_ms: None,
            stall_hold_ms: None,
            allow_microphone: true,
        }
    }
}

/// One entry of `webrtc.ice_servers`.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct IceServer {
    /// `stun:` / `turn:` URLs.
    pub urls: Vec<String>,
    /// TURN user name.
    pub username: Option<String>,
    /// TURN credential.
    pub credential: Option<String>,
}

/// `ffmpeg:`.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct FfmpegSection {
    /// `ffmpeg.bin`: the FFmpeg executable.
    pub bin: Option<PathBuf>,
    /// `ffmpeg.max_processes` (oxrtc only): FFmpeg processes at once, stills
    /// included; `None` is the default. go2rtc reads the key as a template
    /// nothing names, so a file that carries it still runs there.
    pub max_processes: Option<usize>,
    /// `ffmpeg.max_memory_mib` (oxrtc only): the address space of each FFmpeg
    /// confined on Linux, in MiB; `None` is the default (4096). Read as a
    /// template nothing names by go2rtc, like `max_processes`.
    pub max_memory_mib: Option<usize>,
    /// `ffmpeg.native_audio` (oxrtc only): a sound transcode of G.711 or L16
    /// that oxrtc can read itself is made in process, with no FFmpeg (W5,
    /// D37); `None` is the default (on). go2rtc reads it as a template
    /// nothing names.
    pub native_audio: Option<bool>,
    /// `ffmpeg.video_fallback` (oxrtc only): a camera's picture is encoded in
    /// H.264, one FFmpeg per stream, for a reader that cannot decode it (D57,
    /// CDC5); `None` is the default (on). go2rtc reads it as a template
    /// nothing names.
    pub video_fallback: Option<bool>,
    /// `ffmpeg.h265_to_h264`: the earlier name of `video_fallback`, which
    /// wins when both are set.
    pub h265_to_h264: Option<bool>,
    /// `ffmpeg.allow_files` (oxrtc only, F16 FFIN3): the absolute directories
    /// and files an `ffmpeg:` source may read and `GET /api/ffmpeg/files`
    /// lists; empty (the default) is no file input. File only.
    pub allow_files: Vec<PathBuf>,
    /// `ffmpeg.allow_devices` (oxrtc only, F16 FFIN3): whether `ffmpeg:` may
    /// open the machine's cameras and microphones and
    /// `GET /api/ffmpeg/devices` lists them; `None` is the default (off).
    pub allow_devices: Option<bool>,
    /// `ffmpeg.allow_screen` (oxrtc only, F16 FFIN3): whether `ffmpeg:` may
    /// capture the screen; `None` is the default (off). File only.
    pub allow_screen: Option<bool>,
    /// `ffmpeg.allow_listen` (oxrtc only, F16 FFIN3): whether an `ffmpeg:`
    /// input may open a listening socket (a UDP or multicast receiver, a
    /// TCP, SRT or RTMP server); `None` is the default (off). File only.
    pub allow_listen: Option<bool>,
    /// Every other key: named argument templates.
    pub templates: BTreeMap<String, String>,
}

fn secret(value: &Option<String>) -> Option<&'static str> {
    value.as_ref().map(|_| "***")
}

impl fmt::Debug for ApiConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiConfig")
            .field("listen", &self.listen)
            .field("username", &self.username)
            .field("password", &secret(&self.password))
            .field("token", &secret(&self.token))
            .field("allow_unauthenticated", &self.allow_unauthenticated)
            .field("max_connections", &self.max_connections)
            .field("max_connections_per_ip", &self.max_connections_per_ip)
            .field("y4m_max_pixels", &self.y4m_max_pixels)
            .field("y4m_max_fps", &self.y4m_max_fps)
            .field("origin", &self.origin)
            .field("frame_ancestors", &self.frame_ancestors)
            .field("streams", &self.streams)
            .field("output_memory", &self.output_memory)
            .field("permissions", &self.permissions)
            .field("reported_version", &self.reported_version)
            .field("web_ui", &self.web_ui)
            .field("v3", &self.v3)
            .field("mediamtx_routes", &self.mediamtx_routes)
            .field("timeouts", &self.timeouts)
            .field("tls", &self.tls)
            .field("unix_listen", &self.unix_listen)
            .field("base_path", &self.base_path)
            .field("trusted_proxies", &self.trusted_proxies)
            .field("rtsp_to_web", &self.rtsp_to_web)
            .field("ingest", &self.ingest)
            .finish()
    }
}

impl fmt::Debug for IceServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let urls: Vec<String> = self.urls.iter().map(|u| oxrtc_core::spec::redact(u)).collect();
        // The TURN user name is half of the credential: openIVR's relay
        // writes its expiry and the site it bills into it.
        f.debug_struct("IceServer")
            .field("urls", &urls)
            .field("username", &secret(&self.username))
            .field("credential", &secret(&self.credential))
            .finish()
    }
}

impl fmt::Debug for FfmpegSection {
    /// Templates are redacted too: an operator may write a fixed input URL,
    /// credentials included, into one.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let templates: BTreeMap<&str, String> =
            self.templates.iter().map(|(name, text)| (name.as_str(), oxrtc_core::spec::redact(text))).collect();
        f.debug_struct("FfmpegSection")
            .field("bin", &self.bin)
            .field("max_processes", &self.max_processes)
            .field("max_memory_mib", &self.max_memory_mib)
            .field("native_audio", &self.native_audio)
            .field("video_fallback", &self.video_fallback)
            .field("h265_to_h264", &self.h265_to_h264)
            .field("allow_files", &self.allow_files)
            .field("allow_devices", &self.allow_devices)
            .field("allow_screen", &self.allow_screen)
            .field("allow_listen", &self.allow_listen)
            .field("templates", &templates)
            .finish()
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let streams: Vec<(&str, Vec<String>)> = self
            .streams
            .iter()
            .map(|(name, sources)| (name.as_str(), sources.iter().map(|s| oxrtc_core::spec::redact(s)).collect()))
            .collect();
        f.debug_struct("Config")
            .field("api", &self.api)
            .field("rtsp", &self.rtsp)
            .field("webrtc", &self.webrtc)
            .field("streams", &streams)
            .field("preload", &self.preload)
            .field("publish", &self.publish)
            .field("ffmpeg", &self.ffmpeg)
            .field("hls", &self.hls)
            .field("record", &self.record)
            .field("talk", &self.talk)
            .field("onvif", &self.onvif)
            .field("rtmp", &self.rtmp)
            .field("always_available", &self.always_available)
            .field("hooks", &self.hooks)
            .field("hass", &self.hass)
            .field("sources", &self.sources)
            .field("playback", &self.playback)
            .field("vendors", &self.vendors)
            .field("log", &self.log)
            .field("app", &self.app)
            .field("paths", &self.paths)
            .finish()
    }
}

/// Reads and parses a configuration file. Warnings about unknown keys are
/// logged (they never hold a value, only a key name).
pub fn load(path: &Path) -> Result<Config, ConfigError> {
    load_layers(&[Layer::File(path.to_owned())])
}

/// [`parse`] for the text of a FILE as it will be read (F22LD2): its `env:`
/// section learned and its `${NAME}` expressions replaced from this process's
/// environment, as a check of a text nobody has loaded must see it. Nothing it
/// finds is registered as a secret.
pub fn parse_file_text(text: &str) -> Result<(Config, Vec<String>), ConfigError> {
    let mut ctx = ExpandContext::from_process().checking();
    let mut warnings = ctx.learn_env(text);
    let done = expand(text, &ctx)?;
    warnings.extend(done.warnings);
    let (config, said) = parse(&done.text)?;
    warnings.extend(said);
    Ok((config, warnings))
}

/// Parses configuration text. Returns the configuration and one warning per
/// unknown key (ignored).
pub fn parse(text: &str) -> Result<(Config, Vec<String>), ConfigError> {
    if text.len() > MAX_CONFIG_BYTES {
        return Err(ConfigError::TooLarge { limit: MAX_CONFIG_BYTES });
    }
    yaml::parse(text)
}
