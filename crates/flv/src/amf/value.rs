//! A value of either format. Where AMF3 has a type AMF0 has too, both read as
//! the same variant, so that a command reads the same whichever its sender
//! chose.

use bytes::Bytes;

/// One AMF value.
///
/// Strings are text: bytes that are not UTF-8 (a camera that writes its title
/// in another encoding) are replaced by U+FFFD instead of refusing the whole
/// message. Properties keep their order, and a name that appears twice is
/// kept twice ([`AmfValue::get`] answers the first).
#[derive(Debug, Clone, PartialEq)]
pub enum AmfValue {
    /// A double. AMF3's 29-bit integer reads as one too.
    Number(f64),
    /// True or false.
    Boolean(bool),
    /// A string, short or long.
    String(String),
    /// An anonymous object.
    Object(Vec<(String, AmfValue)>),
    /// Null.
    Null,
    /// Undefined.
    Undefined,
    /// AMF0's "unsupported" marker: a value the sender could not write.
    Unsupported,
    /// An associative array: what `onMetaData` is written as.
    EcmaArray(Vec<(String, AmfValue)>),
    /// A dense array.
    StrictArray(Vec<AmfValue>),
    /// An AMF3 array with both named and numbered elements.
    MixedArray {
        /// The named elements.
        named: Vec<(String, AmfValue)>,
        /// The numbered ones, from 0.
        dense: Vec<AmfValue>,
    },
    /// A date.
    Date {
        /// Milliseconds since 1970-01-01 UTC.
        millis: f64,
        /// AMF0's time zone field, which the specification leaves unused (0).
        timezone: i16,
    },
    /// An XML document, as text.
    XmlDocument(String),
    /// An object of a named class.
    TypedObject {
        /// The class name.
        class: String,
        /// Its properties.
        members: Vec<(String, AmfValue)>,
    },
    /// AMF3's byte array.
    ByteArray(Bytes),
    /// AMF3's vector of signed 32-bit integers.
    VectorInt(Vec<i32>),
    /// AMF3's vector of unsigned 32-bit integers.
    VectorUint(Vec<u32>),
    /// AMF3's vector of doubles.
    VectorDouble(Vec<f64>),
    /// AMF3's vector of objects.
    VectorObject {
        /// The element type's name.
        class: String,
        /// The elements.
        values: Vec<AmfValue>,
    },
    /// AMF3's dictionary.
    Dictionary(Vec<(AmfValue, AmfValue)>),
}

impl AmfValue {
    /// The text of a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    /// The value of a number.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(*number),
            _ => None,
        }
    }

    /// The value of a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Boolean(value) => Some(*value),
            _ => None,
        }
    }

    /// The named properties of an object, a typed object or an associative
    /// array.
    pub fn members(&self) -> Option<&[(String, AmfValue)]> {
        match self {
            Self::Object(members) | Self::EcmaArray(members) => Some(members),
            Self::TypedObject { members, .. } => Some(members),
            Self::MixedArray { named, .. } => Some(named),
            _ => None,
        }
    }

    /// The property of that name, when this value has properties.
    pub fn get(&self, name: &str) -> Option<&AmfValue> {
        self.members()?.iter().find(|(key, _)| key == name).map(|(_, value)| value)
    }

    /// An anonymous object of the properties given, in order.
    pub fn object<'a>(members: impl IntoIterator<Item = (&'a str, AmfValue)>) -> Self {
        Self::Object(members.into_iter().map(|(name, value)| (name.to_owned(), value)).collect())
    }
}

impl From<f64> for AmfValue {
    fn from(number: f64) -> Self {
        Self::Number(number)
    }
}

impl From<bool> for AmfValue {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}

impl From<&str> for AmfValue {
    fn from(text: &str) -> Self {
        Self::String(text.to_owned())
    }
}
