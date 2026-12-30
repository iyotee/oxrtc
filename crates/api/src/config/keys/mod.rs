//! The key registry: every key the configuration parser accepts, as data
//! (F22KY1, PLAN-F22-CONFIG.md 4.3).
//!
//! One row per key: its dotted path (`api.listen`; a map keyed by a name has
//! one row with a `<name>` segment; a list of maps has `[]`), its [`Kind`],
//! its default, whether its value is a secret, a one-sentence summary and how
//! a reload treats it. The registry is read by tools - the JSON Schema
//! ([`super::schema`]), the page checks, the reload planner - and never by a
//! request, so a row costs nothing at run time.
//!
//! It is held to the parser both ways by `apps/oxrtc/tests/registry.rs`: every
//! key the parser's match arms name is a row, and every row's valid samples
//! parse and its refused samples are refused with an error that names the key.
//! A lane that adds a key to the parser without its row fails that test with
//! the row to write; a section a lane adds is one file here.

use serde_norway::Value;

mod always;
mod api;
mod app;
mod env;
mod ffmpeg;
mod hass;
mod hls;
mod hooks;
mod log;
mod metrics;
mod not_read;
mod onvif;
mod paths;
mod playback;
mod preload;
mod profiling;
mod publish;
mod record;
mod rtmp;
mod rtsp;
mod samples;
mod sources;
mod streams;
mod talk;
mod vendors;
mod webrtc;

pub use not_read::{NOT_READ, NotRead, NotReadScope};

/// What a number counts, for the schema's description and the samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// A plain count (connections, sessions, streams).
    Count,
    /// Milliseconds.
    Millis,
    /// Seconds.
    Seconds,
    /// Mebibytes.
    Mib,
    /// Kibibytes.
    Kib,
}

/// The shape of a key's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `true` or `false`.
    Bool,
    /// Any text.
    Text,
    /// A whole number from `min` to `max` (no upper bound when `None`).
    Int {
        /// Smallest value the parser accepts.
        min: u64,
        /// Largest value the parser accepts.
        max: Option<u64>,
        /// What the number counts.
        unit: Unit,
    },
    /// A `host:port` (or `:port`) listen or bind address, or a bare IP.
    Address,
    /// An `http://` or `https://` address with a host.
    Url,
    /// An IP address of this host.
    Ip,
    /// An IP address or a network (`192.168.1.5`, `10.0.0.0/8`).
    Network,
    /// A colour written `#rrggbb`.
    Color,
    /// A value of several shapes (a name, a list or a map), described by the
    /// key's own page: the schema does not restrict it.
    Any,
    /// A file or directory path.
    Path,
    /// A PEM text, or the path of a file holding it.
    Pem,
    /// One of a fixed set of words.
    Enum(&'static [&'static str]),
    /// A list of values.
    List(&'static Kind),
    /// One value, or a list of them.
    OneOrMany(&'static Kind),
    /// Two UDP ports: `[low, high]` or `"low-high"`.
    Ports,
    /// A share (`"12.5%"`) or a size (`256`, `"256MiB"`).
    Memory,
    /// `"*"`, an origin, or a list of origins.
    Origins,
    /// A list of maps with keys of their own (`webrtc.ice_servers`).
    Records,
    /// A map whose keys are rows of their own (`rtsp.client`, `hass.entities`).
    Section,
    /// A text of a shape the parser checks and no general kind says (a media
    /// type, an event name): the samples are written with the row.
    Sampled {
        /// Texts the parser must accept.
        valid: &'static [&'static str],
        /// Texts the parser must refuse.
        refused: &'static [&'static str],
    },
}

/// How a running server treats a change to the key (4.4's seam: every row
/// reads `Restart` until the component that applies it live says otherwise).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reload {
    /// The change takes effect at the next start.
    Restart,
    /// A reload applies the change to the running server at once, whatever
    /// the file's other changes are (F22RL3: the API's own settings).
    Live,
}

/// One key of the configuration.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    /// Dotted path: `api.listen`, `streams.<name>`, `webrtc.ice_servers[].urls`.
    pub path: &'static str,
    /// The shape of the value.
    pub kind: Kind,
    /// The default as the page writes it (`None`: absent, or computed).
    pub default: Option<&'static str>,
    /// The value is a credential: never logged, never in an error.
    pub secret: bool,
    /// What a reload does with a change.
    pub reload: Reload,
    /// Other keys a sample of this one needs to be a document the parser
    /// accepts (`api.username` is read with `api.password`): path and text.
    pub with: &'static [(&'static str, &'static str)],
    /// The first sentence of what the key does.
    pub summary: &'static str,
}

impl Key {
    /// The section: the first segment of the path.
    pub fn section(&self) -> &'static str {
        self.path.split('.').next().unwrap_or(self.path)
    }

    /// The last segment, without the `[]` of a list element.
    pub fn leaf(&self) -> &'static str {
        self.path.rsplit('.').next().unwrap_or(self.path)
    }

    /// The row stands for any name (`streams.<name>`, `log.<module>`, `env.<NAME>`).
    pub fn is_named(&self) -> bool {
        self.path.contains('<')
    }

    /// The row's last segment is the name itself (`streams.<name>`): the key
    /// has no name of its own to find in a message, only its section's.
    pub fn is_any_name(&self) -> bool {
        self.leaf().starts_with('<')
    }

    /// The document that sets this key to `value`, with the companions the key
    /// needs: a tree the parser reads.
    pub fn document(&self, value: Value) -> Value {
        samples::document(self, value)
    }

    /// [`Key::document`] written as the YAML text a file would hold.
    pub fn document_text(&self, value: Value) -> String {
        serde_norway::to_string(&self.document(value)).unwrap_or_default()
    }
}

impl Kind {
    /// Values the parser must accept for a key of this kind.
    pub fn valid(&self) -> Vec<Value> {
        samples::valid(self)
    }

    /// Values the parser must refuse for a key of this kind.
    pub fn refused(&self) -> Vec<Value> {
        samples::refused(self)
    }
}

/// Every section's rows, in the order of the page.
pub const SECTIONS: [&[Key]; 24] = [
    api::KEYS,
    rtsp::KEYS,
    webrtc::KEYS,
    rtmp::KEYS,
    streams::KEYS,
    publish::KEYS,
    preload::KEYS,
    ffmpeg::KEYS,
    hls::KEYS,
    record::KEYS,
    playback::KEYS,
    talk::KEYS,
    onvif::KEYS,
    always::KEYS,
    hass::KEYS,
    hooks::KEYS,
    sources::KEYS,
    vendors::KEYS,
    log::KEYS,
    app::KEYS,
    profiling::KEYS,
    metrics::KEYS,
    paths::KEYS,
    env::KEYS,
];

/// Every row.
pub fn all() -> impl Iterator<Item = &'static Key> {
    SECTIONS.iter().flat_map(|rows| rows.iter())
}

/// The row of a path.
pub fn find(path: &str) -> Option<&'static Key> {
    all().find(|key| key.path == path)
}

#[cfg(test)]
mod tests;
