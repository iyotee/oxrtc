//! `api.allow_*` (oxrtc only, D48): what the API may change in the server.
//!
//! Set in the file alone: no route can turn one on (a configuration written
//! through the API keeps the file's values, `crate::control`).

use serde_norway::Value;

use super::ConfigError;

/// Which of the API's routes that change the server answer; the others are
/// refused with `403`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    /// `api.allow_stream_changes` (default `true`): `PUT`, `PATCH`, `POST`
    /// and `DELETE /api/streams`. On by default because openIVR and Home
    /// Assistant both add their cameras that way, and a stream's sources are
    /// held to the same rules as the file's (no scheme runs a command or reads
    /// a file).
    pub stream_changes: bool,
    /// `api.allow_config_read`: `GET /api/config`, the file as written -
    /// camera and API credentials included.
    pub config_read: bool,
    /// `api.allow_config_write`: `POST` and `PATCH /api/config` (and the
    /// read, which an editor needs).
    pub config_write: bool,
    /// `api.allow_restart`: `POST /api/restart`.
    pub restart: bool,
    /// `api.allow_exit`: `POST /api/exit`.
    pub exit: bool,
    /// `api.allow_reload` (`F22RL1`, D48's rule: off by default, like every
    /// route that acts): `POST` and `GET /api/reload`.
    pub reload: bool,
    /// `api.allow_kick` (default `true`, F21C1): `POST
    /// /api/v1/streams/{name}/restart` and `/kick`, and the sessions
    /// `kick` of F21C2 - no more power than `DELETE /api/streams`, which is
    /// on by default too.
    pub allow_kick: bool,
    /// `api.allow_hooks_test` (default `false`, F23 HKB1): `POST
    /// /api/hooks/test`, which sends a synthetic event to one configured
    /// endpoint. Off because it makes the server send a request on a caller's
    /// word, even if only to the operator's own receivers.
    pub hooks_test: bool,
    /// `api.allow_path_changes` (default `false`, N-PATHS-REGEX PF2, D48's
    /// rule): the routes that add, patch, replace and delete a path
    /// configuration at run time (MediaMTX's `/v3/config/paths/*` and
    /// oxrtc's own). Off because a path entry can name a source and a hook.
    /// `api.allow_config_write` decides whether the change is kept in the file.
    pub path_changes: bool,
    /// `api.allow_talk` (default `true`, F12B2): a page may talk to a
    /// stream's speaker through its WebRTC microphone line (`/api/ws` and
    /// `POST /api/webrtc`). On by default because go2rtc's own page and the
    /// WebRTC Camera card do it unasked, and a page that has no speaker to
    /// reach holds nothing; the line is bounded in number, per address and in
    /// time (`talk:`). `webrtc.allow_microphone` is the same switch on the
    /// WebRTC side: either `false` refuses the line, with the key named.
    pub talk: bool,
    /// `api.allow_ingest` (default `false`, F14 TSOUT3, D48's rule): `POST
    /// /api/stream.ts?dst=<stream>` and `POST /api/stream?dst=<stream>`, a
    /// sender (FFmpeg, a script) pushing media into a stream over HTTP. Off
    /// because it makes the server read a body for as long as the sender
    /// writes it and replaces what feeds the stream; go2rtc allows it to
    /// whoever holds the API credential.
    pub ingest: bool,
}

impl Default for Permissions {
    fn default() -> Self {
        Self {
            stream_changes: true,
            config_read: false,
            config_write: false,
            restart: false,
            exit: false,
            reload: false,
            allow_kick: true,
            hooks_test: false,
            path_changes: false,
            talk: true,
            ingest: false,
        }
    }
}

impl Permissions {
    /// Whether `GET /api/config` answers.
    pub fn reads_config(&self) -> bool {
        self.config_read || self.config_write
    }
}

/// `api.reported_version` (oxrtc only, D48): what `GET /api`'s `version` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReportedVersion {
    /// `go2rtc` (the default): the go2rtc API this server answers, the release
    /// as build metadata (`1.9.15+oxrtc.0.2.0`), which go2rtc's clients check.
    #[default]
    Go2rtc,
    /// `oxrtc`: the release alone (`0.2.0`), as before 0.3.0, for a tool that
    /// compares `version` with oxrtc's releases (`oxrtc_version` says it in
    /// both cases).
    Oxrtc,
}

/// Reads `api.reported_version`.
pub(super) fn reported_version(value: &Value, path: &str) -> Result<ReportedVersion, ConfigError> {
    match value {
        Value::Null => Ok(ReportedVersion::default()),
        Value::String(s) if s == "go2rtc" => Ok(ReportedVersion::Go2rtc),
        Value::String(s) if s == "oxrtc" => Ok(ReportedVersion::Oxrtc),
        _ => Err(ConfigError::Invalid(format!("{path}: expected go2rtc or oxrtc"))),
    }
}

/// Every `api.` key of a permission, in the order the documents list them.
pub const PERMISSION_KEYS: [&str; 11] = [
    "allow_stream_changes",
    "allow_config_read",
    "allow_config_write",
    "allow_restart",
    "allow_exit",
    "allow_reload",
    "allow_kick",
    "allow_hooks_test",
    "allow_path_changes",
    "allow_talk",
    "allow_ingest",
];

/// Reads `api.<key>` into `permissions` when it is a permission; whether it was.
pub(super) fn key(permissions: &mut Permissions, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    let slot = match key {
        "allow_stream_changes" => &mut permissions.stream_changes,
        "allow_config_read" => &mut permissions.config_read,
        "allow_config_write" => &mut permissions.config_write,
        "allow_restart" => &mut permissions.restart,
        "allow_exit" => &mut permissions.exit,
        "allow_reload" => &mut permissions.reload,
        "allow_kick" => &mut permissions.allow_kick,
        "allow_hooks_test" => &mut permissions.hooks_test,
        "allow_path_changes" => &mut permissions.path_changes,
        "allow_talk" => &mut permissions.talk,
        "allow_ingest" => &mut permissions.ingest,
        _ => return Ok(false),
    };
    match value {
        Value::Bool(b) => *slot = *b,
        // An empty value keeps the default.
        Value::Null => {}
        _ => return Err(ConfigError::Invalid(format!("{path}: expected true or false"))),
    }
    Ok(true)
}
