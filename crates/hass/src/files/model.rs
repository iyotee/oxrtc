//! The typed camera candidate: what one Home Assistant camera config entry
//! comes to once its files have been read.

use oxrtc_core::spec::SourceSpec;

/// How a static source is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A live stream (RTSP, an MJPEG stream).
    Stream,
    /// One picture per request, asked every `#interval` (a still image URL).
    Snapshot,
}

/// What can be done with a camera.
#[derive(Clone, PartialEq, Eq)]
pub enum Kind {
    /// Home Assistant's files hold the address: an oxrtc source, which may
    /// carry credentials (the `Debug` of a [`SourceSpec`] hides them; only
    /// [`SourceSpec::expose`] hands the text out).
    Static {
        /// The source, with its fragments.
        spec: SourceSpec,
        /// A stream or one picture at a time.
        shape: Shape,
    },
    /// The address is computed at run time by the integration: only the live
    /// API of Home Assistant can serve it. The text says why.
    NeedsLive(String),
    /// Nothing here can serve it. The text says why, and names the lane that
    /// will where there is one.
    Unsupported(String),
}

impl std::fmt::Debug for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Static { spec, shape } => f.debug_struct("Static").field("spec", spec).field("shape", shape).finish(),
            Self::NeedsLive(reason) => f.debug_tuple("NeedsLive").field(reason).finish(),
            Self::Unsupported(reason) => f.debug_tuple("Unsupported").field(reason).finish(),
        }
    }
}

/// A `camera.*` entity of the entity registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CameraEntity {
    /// `camera.front_door`.
    pub entity_id: String,
    /// The name the operator gave it.
    pub name: Option<String>,
    /// The name the integration gave it.
    pub original_name: Option<String>,
    /// The integration's own identifier for it.
    pub unique_id: Option<String>,
    /// Disabled in Home Assistant: the entity does not exist there.
    pub disabled: bool,
}

/// One camera config entry, read from the files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Home Assistant's id for the entry.
    pub entry_id: String,
    /// The integration (`generic`, `mjpeg`, `foscam`...).
    pub domain: String,
    /// The entry's title: go2rtc's only key.
    pub title: String,
    /// The name of the device the entry's camera belongs to, the operator's
    /// own name for it first.
    pub device_name: Option<String>,
    /// The entry's camera entities, in registry order.
    pub entities: Vec<CameraEntity>,
    /// What can be done with it.
    pub kind: Kind,
    /// A short text for a listing: `generic · rtsp · static`,
    /// `reolink · live`.
    pub info: String,
}
