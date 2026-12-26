//! The settings of a path this lane does not serve itself: one slot per
//! family (record, forward, always available, hooks, the per-protocol source
//! keys...), an opaque validated value the owning lane types later, so that
//! no other lane has to edit the path configuration to add its keys.
//!
//! Nothing in a slot is ever printed: a text is shown as its length, a
//! [`Secret`] as `<redacted>`, because a slot holds URLs with credentials
//! (forward destinations), passphrases and commands.

use std::fmt;

/// A text that is not printed: a source URL (it may carry a user name and a
/// password), a fingerprint, a passphrase. `Debug` shows `<redacted>`; a
/// caller that needs the text asks for it with [`Secret::expose`].
#[derive(Clone, PartialEq, Eq, Default, PartialOrd, Ord)]
pub struct Secret(String);

impl Secret {
    /// Wraps `text`.
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The text. Never pass it to a log, an error or a response.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Whether the text is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl From<&str> for Secret {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for Secret {
    fn from(text: String) -> Self {
        Self(text)
    }
}

/// The family a key belongs to: the lane that serves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Family {
    /// The general keys no typed field of the path covers (`srtReadPassphrase`).
    General,
    /// Always available (F24).
    AlwaysAvailable,
    /// Forward (F25).
    Forward,
    /// Record (F19).
    Record,
    /// Authentication, the deprecated per-path credentials (F20).
    Auth,
    /// Publisher keys other than `overridePublisher` (SRT passphrase, RTSP demux).
    Publisher,
    /// RTSP source (F13).
    RtspSource,
    /// MPEG-TS source (F14).
    MpegTs,
    /// RTP source (F14).
    Rtp,
    /// MoQ source (F36).
    Moq,
    /// WHEP source (F29).
    Whep,
    /// Raspberry Pi camera source (F31).
    RpiCamera,
    /// Hooks (F23, F17).
    Hooks,
    /// oxrtc's own additions of a lane.
    Oxrtc,
}

impl Family {
    /// Whether a change to a key of this family changes how the stream's
    /// source is made or who may publish to it, so that the stream is made
    /// again; the others (record, forward, always available, hooks, the
    /// legacy credentials) are applied in place (plan 3.6, decision DF).
    pub const fn recreates(self) -> bool {
        matches!(
            self,
            Self::General
                | Self::Publisher
                | Self::RtspSource
                | Self::MpegTs
                | Self::Rtp
                | Self::Moq
                | Self::Whep
                | Self::RpiCamera
        )
    }
}

/// The value of one key of a slot, typed as the file reads it. `Debug` never
/// shows a text: only its length.
#[derive(Clone, PartialEq, Eq)]
pub enum FamilyValue {
    /// A boolean.
    Bool(bool),
    /// A whole number.
    Int(i64),
    /// A float, as its IEEE bits (so that a configuration is `Eq`).
    Float(u64),
    /// A text (a command, a path, a name from a closed set).
    Text(String),
    /// A text that is a secret.
    Secret(Secret),
    /// A duration in nanoseconds (Go's `time.Duration`).
    Duration(i64),
    /// A size in bytes.
    Size(u64),
    /// A list of whole numbers.
    Uints(Vec<u64>),
    /// A list of floats, as bits.
    Floats(Vec<u64>),
    /// A list of texts (networks, hosts).
    Strings(Vec<String>),
    /// A list of records (forward destinations, tracks): key and value.
    Records(Vec<Vec<(String, FamilyValue)>>),
}

impl FamilyValue {
    /// The boolean, if this is one.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// The text, if this is one (not a secret).
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            _ => None,
        }
    }

    /// Whether the value is the empty text, the empty list or `false`: the
    /// value of a key that is not set.
    pub fn is_unset(&self) -> bool {
        match self {
            Self::Bool(value) => !value,
            Self::Text(value) => value.is_empty(),
            Self::Secret(value) => value.is_empty(),
            Self::Uints(value) | Self::Floats(value) => value.is_empty(),
            Self::Strings(value) => value.is_empty(),
            Self::Records(value) => value.is_empty(),
            Self::Int(_) | Self::Float(_) | Self::Duration(_) | Self::Size(_) => false,
        }
    }

    /// How many values and nested values this holds, for the bound on a slot.
    pub fn weight(&self) -> usize {
        match self {
            Self::Uints(value) | Self::Floats(value) => value.len().max(1),
            Self::Strings(value) => value.len().max(1),
            Self::Records(rows) => {
                rows.iter().map(|row| row.iter().map(|(_, v)| v.weight()).sum::<usize>()).sum::<usize>().max(1)
            }
            _ => 1,
        }
    }
}

impl fmt::Debug for FamilyValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(value) => write!(f, "Bool({value})"),
            Self::Int(value) => write!(f, "Int({value})"),
            Self::Float(bits) => write!(f, "Float({})", f64::from_bits(*bits)),
            Self::Text(value) => write!(f, "Text(<{} bytes>)", value.len()),
            Self::Secret(_) => f.write_str("Secret(<redacted>)"),
            Self::Duration(nanos) => write!(f, "Duration({nanos}ns)"),
            Self::Size(bytes) => write!(f, "Size({bytes})"),
            Self::Uints(value) => write!(f, "Uints(<{} values>)", value.len()),
            Self::Floats(value) => write!(f, "Floats(<{} values>)", value.len()),
            Self::Strings(value) => write!(f, "Strings(<{} values>)", value.len()),
            Self::Records(value) => write!(f, "Records(<{} records>)", value.len()),
        }
    }
}

/// One key of a family: the family that serves it and its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    /// The family.
    pub family: Family,
    /// The value.
    pub value: FamilyValue,
}

impl Slot {
    /// A slot of `family` holding `value`.
    pub fn new(family: Family, value: FamilyValue) -> Self {
        Self { family, value }
    }
}
