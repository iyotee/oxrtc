//! The seam between the file side (HASIMP: the index of Home Assistant's own
//! files) and the drivers that serve a camera: a name goes in, what the files
//! say of it comes out. The `hass:` driver asks it first; the live API, the
//! HomeKit proxy mode and the listing ask the same question through it, so a
//! name means one thing wherever it is typed.

use oxrtc_core::SourceSpec;

use crate::files::Shape;

/// What a name resolved to in the files.
#[derive(Debug, Clone)]
pub enum Resolution {
    /// The files hold the camera's address.
    Found(Found),
    /// No camera of that name; the nearest names, at most five.
    NotFound {
        /// Names an operator may have meant.
        near: Vec<String>,
    },
    /// Two cameras answer to it. The text names both and says what to type.
    Ambiguous(String),
    /// The camera exists but its address is computed at run time: only the
    /// live API of Home Assistant serves it.
    NeedsLive {
        /// The camera's entity id, when the files name one.
        entity_id: Option<String>,
        /// Why the files cannot serve it.
        reason: String,
    },
    /// The camera exists and nothing here can serve it. The text says why.
    Unsupported(String),
    /// The files could not be read (yet): the text says why. A source that has
    /// another way (the live API) goes on to it.
    Unavailable(String),
}

/// A camera whose address the files hold.
#[derive(Debug, Clone)]
pub struct Found {
    /// The address, with its options. It may hold credentials: its `Debug` and
    /// `Display` are redacted and only [`SourceSpec::expose`] hands the text out.
    pub spec: SourceSpec,
    /// A stream, or one picture at a time.
    pub shape: Shape,
    /// What to call it in a message: the entry's title.
    pub title: String,
    /// The camera's entity id, when the files name one.
    pub entity_id: Option<String>,
}

/// The cameras Home Assistant's files and the operator's own table describe.
pub trait StaticSources: Send + Sync + 'static {
    /// What `key` (a title, an entity id, a name, a unique id, an entry id)
    /// names. No I/O: it reads what the last reading of the files left.
    fn lookup(&self, key: &str) -> Resolution;

    /// Reads the files again when they changed since the last reading. Blocking:
    /// call it from a blocking task. A file that cannot be read keeps the last
    /// good reading.
    fn refresh(&self) {}
}
