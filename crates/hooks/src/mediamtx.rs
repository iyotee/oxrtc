//! MediaMTX 1.21.3's hooks, mapped onto the catalogue (read from its source
//! `internal/hooks/*.go`, `conf/path.go` and `defs/api_path.go`, and measured
//! on the binary: `docs/plans/.../PLAN-F23-HOOKS.md` section 2.1).
//!
//! The template engine (`HKA2`) takes MediaMTX's variable spellings from
//! here, the migration (`HKB3`) the hook names, the readers' type strings
//! the events' `reader_type`, `source_type` and `conn_type`.

use crate::kind::EventKind;

/// Where MediaMTX configures a hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Per path (`paths:` and `pathDefaults:`).
    Path,
    /// Once, in the top-level configuration (`runOnConnect`).
    Global,
}

/// What a variable is made of in oxrtc's event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The event's `stream`.
    Stream,
    /// A field of the event's `data`.
    Data(&'static str),
    /// The groups captured by a regular-expression stream pattern, `G1`, `G2`...
    PatternGroups,
    /// The port of the RTSP listener (MediaMTX's `RTSP_PORT`), from the configuration.
    RtspPort,
}

/// One environment variable MediaMTX hands a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Variable {
    /// MediaMTX's spelling.
    pub name: &'static str,
    /// Where oxrtc takes the value.
    pub from: Source,
    /// MediaMTX gives `url.QueryEscape` of the query, not the query
    /// (measured: `pq%3D1` for `?pq=1`).
    pub query_escaped: bool,
    /// MediaMTX marks it deprecated (`RTSP_PATH`).
    pub deprecated: bool,
}

const fn var(name: &'static str, from: Source) -> Variable {
    Variable { name, from, query_escaped: false, deprecated: false }
}

/// `MTX_PATH`, `RTSP_PATH` (deprecated), `RTSP_PORT`, `G1`...: every path hook has them
/// (`core/path.go` `ExternalCmdEnv`).
pub const PATH_VARIABLES: &[Variable] = &[
    var("MTX_PATH", Source::Stream),
    Variable { deprecated: true, ..var("RTSP_PATH", Source::Stream) },
    var("RTSP_PORT", Source::RtspPort),
    var("G1..Gn", Source::PatternGroups),
];
const QUERY: Variable = Variable { query_escaped: true, ..var("MTX_QUERY", Source::Data("query")) };
const SOURCE_TYPE: Variable = var("MTX_SOURCE_TYPE", Source::Data("source_type"));
const SOURCE_ID: Variable = var("MTX_SOURCE_ID", Source::Data("source_id"));
const READER_TYPE: Variable = var("MTX_READER_TYPE", Source::Data("reader_type"));
const READER_ID: Variable = var("MTX_READER_ID", Source::Data("reader_id"));
const CONN_TYPE: Variable = var("MTX_CONN_TYPE", Source::Data("conn_type"));
const CONN_ID: Variable = var("MTX_CONN_ID", Source::Data("conn_id"));
const SEGMENT_PATH: Variable = var("MTX_SEGMENT_PATH", Source::Data("segment_path"));
const SEGMENT_DURATION: Variable = var("MTX_SEGMENT_DURATION", Source::Data("segment_duration"));

/// One of MediaMTX's hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookRow {
    /// The key (`runOnRead`).
    pub hook: &'static str,
    /// The event that replaces it.
    pub kind: EventKind,
    /// Where the key lives.
    pub scope: Scope,
    /// The variables beyond [`PATH_VARIABLES`] (a path hook) it has.
    pub variables: &'static [Variable],
    /// MediaMTX's deprecated spelling, if any (`runOnReady`).
    pub deprecated_name: Option<&'static str>,
}

const fn row(hook: &'static str, kind: EventKind, scope: Scope, variables: &'static [Variable]) -> HookRow {
    HookRow { hook, kind, scope, variables, deprecated_name: None }
}

/// The thirteen hooks, with the variables each really has: the environment
/// is shared by a hook and its pair (`runOnRead` and `runOnUnread`), and
/// `runOnConnect` has no path at all (`hooks/on_connect.go`).
pub const HOOKS: &[HookRow] = &[
    row("runOnInit", EventKind::StreamCreated, Scope::Path, &[]),
    row("runOnDemand", EventKind::StreamDemand, Scope::Path, &[QUERY]),
    row("runOnUnDemand", EventKind::StreamUndemand, Scope::Path, &[QUERY]),
    HookRow {
        deprecated_name: Some("runOnReady"),
        ..row("runOnAvailable", EventKind::StreamAvailable, Scope::Path, &[QUERY, SOURCE_TYPE, SOURCE_ID])
    },
    HookRow {
        deprecated_name: Some("runOnNotReady"),
        ..row("runOnUnavailable", EventKind::StreamUnavailable, Scope::Path, &[QUERY, SOURCE_TYPE, SOURCE_ID])
    },
    row("runOnOnline", EventKind::StreamOnline, Scope::Path, &[QUERY, SOURCE_TYPE, SOURCE_ID]),
    row("runOnOffline", EventKind::StreamOffline, Scope::Path, &[QUERY, SOURCE_TYPE, SOURCE_ID]),
    row("runOnRead", EventKind::ReaderStarted, Scope::Path, &[QUERY, READER_TYPE, READER_ID]),
    row("runOnUnread", EventKind::ReaderStopped, Scope::Path, &[QUERY, READER_TYPE, READER_ID]),
    row("runOnConnect", EventKind::ConnectionOpened, Scope::Global, &[CONN_TYPE, CONN_ID]),
    row("runOnDisconnect", EventKind::ConnectionClosed, Scope::Global, &[CONN_TYPE, CONN_ID]),
    row("runOnRecordSegmentCreate", EventKind::RecordSegmentCreated, Scope::Path, &[SEGMENT_PATH]),
    row(
        "runOnRecordSegmentComplete",
        EventKind::RecordSegmentCompleted,
        Scope::Path,
        &[SEGMENT_PATH, SEGMENT_DURATION],
    ),
];

/// The row for a key, by its name or its deprecated name; MediaMTX's keys
/// are case-sensitive and so is this.
#[must_use]
pub fn by_hook(key: &str) -> Option<&'static HookRow> {
    HOOKS.iter().find(|r| r.hook == key || r.deprecated_name == Some(key))
}

/// The row the event kind replaces, if MediaMTX has a hook for it.
#[must_use]
pub fn by_kind(kind: EventKind) -> Option<&'static HookRow> {
    HOOKS.iter().find(|r| r.kind == kind)
}

/// Whether the type string names a session or a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The thing that reads or publishes (`MTX_READER_TYPE`, `MTX_SOURCE_TYPE`):
    /// an RTSP session, an RTMP connection.
    Session,
    /// The transport connection (`MTX_CONN_TYPE`): only the connection-oriented
    /// servers have one, and HLS, WebRTC and MoQ have none.
    Connection,
}

/// MediaMTX's type string for what oxrtc's observatory calls `observe_kind`
/// (`rtsp`, `rtsps`, `rtmp`, `rtmps`, `srt`, `webrtc`, `hls_session`, `moq`;
/// `defs/api_path.go` lines 18-63). `None` when MediaMTX has no such type
/// for that role, or oxrtc's kind is not one MediaMTX knows.
#[must_use]
pub fn type_string(observe_kind: &str, role: Role) -> Option<&'static str> {
    Some(match (observe_kind, role) {
        ("rtsp", Role::Session) => "rtspSession",
        ("rtsp", Role::Connection) => "rtspConn",
        ("rtsps", Role::Session) => "rtspsSession",
        ("rtsps", Role::Connection) => "rtspsConn",
        // RTMP has one object for both: its connection.
        ("rtmp", _) => "rtmpConn",
        ("rtmps", _) => "rtmpsConn",
        ("srt", _) => "srtConn",
        ("webrtc", Role::Session) => "webRTCSession",
        ("hls_session", Role::Session) => "hlsSession",
        ("moq", Role::Session) => "moqSession",
        _ => return None,
    })
}

/// The observatory kinds whose servers fire `runOnConnect` and
/// `runOnDisconnect` in MediaMTX (`servers/rtsp/conn.go:81`, `rtmp/conn.go:90`,
/// `srt/conn.go:104`): the set `connection.opened` is fired for.
pub const CONNECTION_KINDS: &[&str] = &["rtsp", "rtsps", "rtmp", "rtmps", "srt"];

/// Every reader type MediaMTX names (`defs/api_path.go` 48-63), less `hidden`.
pub const READER_TYPES: &[&str] = &[
    "hlsSession",
    "rtmpConn",
    "rtmpsConn",
    "rtspConn",
    "rtspSession",
    "rtspsConn",
    "rtspsSession",
    "srtConn",
    "webRTCSession",
    "moqSession",
];
