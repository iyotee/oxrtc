//! The bounds and the trust a Home Assistant client runs with: what `hass:`
//! in the configuration becomes (`oxrtc_api::config::HassSection` holds the
//! file's text and ranges; the binary builds this from it, so that this
//! crate never depends on the API crate).

use std::time::Duration;

use crate::token::TokenSource;

/// Times a token Home Assistant refused is sent again before it is held back
/// until it changes (`hass.auth_attempts`).
pub const DEFAULT_AUTH_ATTEMPTS: u32 = 3;
/// Most Home Assistant instances held at once (`hass.max_connections`).
pub const DEFAULT_MAX_CONNECTIONS: usize = 4;
/// Most WebRTC sessions at once (`hass.max_sessions`); used by the WebRTC mode.
pub const DEFAULT_MAX_SESSIONS: usize = 16;
/// How long the TCP connect, TLS and upgrade may take (`hass.connect_timeout_ms`).
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_millis(10_000);
/// How long a command waits for its answer (`hass.command_timeout_ms`).
pub const DEFAULT_COMMAND_TIMEOUT: Duration = Duration::from_millis(15_000);
/// The largest message taken, in MiB (`hass.max_message_mib`).
pub const DEFAULT_MAX_MESSAGE_MIB: usize = 16;
/// How often the camera listing is read again (`hass.refresh_s`).
pub const DEFAULT_REFRESH: Duration = Duration::from_secs(60);
/// Commands in flight on one connection at most (not a key: a bound of the client).
pub const MAX_PENDING: usize = 64;
/// Subscriptions on one connection at most (not a key).
pub const MAX_SUBSCRIPTIONS: usize = 16;
/// Home Assistant's own ping: sent every this long on a quiet connection.
pub const PING_EVERY: Duration = Duration::from_secs(30);
/// The connection is dead when its pong is later than this.
pub const PONG_WITHIN: Duration = Duration::from_secs(10);
/// A shared connection closes this long after its last user left.
pub const IDLE_CLOSE: Duration = Duration::from_secs(30);

/// A Home Assistant instance the configuration names.
#[derive(Clone)]
pub struct Instance {
    /// `hass.url`: `http://host:8123` or `https://host`.
    pub url: String,
    /// `hass.token`, or `hass.token_file` (read at each connection).
    pub token: TokenSource,
}

/// The Supervisor's proxy to Home Assistant, which an add-on reaches at
/// `http://supervisor/core` with the token the Supervisor gave it.
#[derive(Clone)]
pub struct Supervisor {
    /// `hass.supervisor_url`: the Supervisor's address (`http://supervisor`).
    pub url: String,
    /// `SUPERVISOR_TOKEN` (or `hass.token`/`hass.token_file`, for a proof).
    pub token: TokenSource,
}

impl std::fmt::Debug for Supervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Supervisor").field("token", &"***").finish_non_exhaustive()
    }
}

/// Where the Supervisor is unless `hass.supervisor_url` says otherwise.
pub const DEFAULT_SUPERVISOR_URL: &str = "http://supervisor";

impl std::fmt::Debug for Instance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The URL may carry a path prefix of the operator's; the token never prints.
        f.debug_struct("Instance").field("token", &"***").finish_non_exhaustive()
    }
}

/// What the client runs with.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The instance of `hass.url` and its token, if configured.
    pub instance: Option<Instance>,
    /// The Supervisor's proxy, when this server runs as an add-on or the file
    /// asks for it; `hass://supervisor` sources use it.
    pub supervisor: Option<Supervisor>,
    /// Whether `hass:<name>` goes to the Supervisor rather than to
    /// `hass.url`: `hass.supervisor: true`, or the Supervisor's token set
    /// with no `hass.url`.
    pub supervisor_first: bool,
    /// `hass.verify`: check the certificate of a `wss://` instance.
    pub verify: bool,
    /// `hass.ca_file`, as DER certificates.
    pub extra_roots: Vec<Vec<u8>>,
    /// `hass.auth_attempts`: times a refused token is sent before it is held back.
    pub auth_attempts: u32,
    /// `hass.max_connections`.
    pub max_connections: usize,
    /// `hass.max_sessions`.
    pub max_sessions: usize,
    /// `hass.connect_timeout_ms`.
    pub connect_timeout: Duration,
    /// `hass.command_timeout_ms`.
    pub command_timeout: Duration,
    /// `hass.max_message_mib`, in bytes.
    pub max_message: usize,
    /// How often a quiet connection pings.
    pub ping_every: Duration,
    /// How late a pong may be.
    pub pong_within: Duration,
    /// How long an unused connection stays open.
    pub idle_close: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            instance: None,
            supervisor: None,
            supervisor_first: false,
            verify: true,
            extra_roots: Vec::new(),
            auth_attempts: DEFAULT_AUTH_ATTEMPTS,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_sessions: DEFAULT_MAX_SESSIONS,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            command_timeout: DEFAULT_COMMAND_TIMEOUT,
            max_message: DEFAULT_MAX_MESSAGE_MIB << 20,
            ping_every: PING_EVERY,
            pong_within: PONG_WITHIN,
            idle_close: IDLE_CLOSE,
        }
    }
}
