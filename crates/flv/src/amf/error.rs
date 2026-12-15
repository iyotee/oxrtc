//! Why a message was refused, or a value not written. No variant carries a
//! byte of a string: these are logged.

/// A message that was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("AMF at byte {offset}: {kind}")]
pub struct AmfError {
    /// Where the reading stopped, from the start of the message.
    pub offset: usize,
    /// Why.
    pub kind: AmfErrorKind,
}

/// Why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AmfErrorKind {
    /// The message ends inside a value, or declares more than it holds.
    #[error("the message ends inside a value")]
    Truncated,
    /// A type marker neither format defines.
    #[error("unknown type marker {0:#04x}")]
    Marker(u8),
    /// AMF0's movie clip and record set, which the specification reserves.
    #[error("a reserved type (movie clip or record set)")]
    Reserved,
    /// An object end marker where a value was expected.
    #[error("an object end where a value was expected")]
    ObjectEnd,
    /// An AMF3 object whose class serialises itself: its layout is not in
    /// the message.
    #[error("an externalizable AMF3 object is not read")]
    Externalizable,
    /// Containers nested deeper than the limit.
    #[error("containers nested too deep")]
    TooDeep,
    /// A container with more members than the limit.
    #[error("too many members in one container")]
    TooManyMembers,
    /// A string, XML text or byte array over the limit.
    #[error("a string over the limit")]
    StringTooLong,
    /// More values than the limit.
    #[error("too many values")]
    TooManyValues,
    /// A reference table over the limit.
    #[error("too many referenced entries")]
    TooManyReferences,
    /// A reference to an entry that does not exist.
    #[error("a reference to an entry that does not exist")]
    UnknownReference,
    /// A reference to a container that is still being read: a value that
    /// contains itself.
    #[error("a container that contains itself")]
    CircularReference,
    /// References repeat more text than the limit.
    #[error("references repeat too much")]
    TooMuchRepeated,
    /// An AMF3 message that does not start with its zero byte.
    #[error("an AMF3 message that does not start with a zero byte")]
    MessageFormat,
}

/// A value [`write_value`](super::write_value) does not write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AmfWriteError {
    /// A type only AMF3 has: AMF0 is what is written.
    #[error("a type only AMF3 has")]
    Amf3Only,
    /// A property or class name over 65,535 bytes.
    #[error("a name over 65535 bytes")]
    NameTooLong,
    /// A string or a container too long for its 32-bit length.
    #[error("too long for AMF0")]
    TooLong,
    /// Containers nested deeper than [`MAX_WRITE_DEPTH`](super::MAX_WRITE_DEPTH).
    #[error("containers nested too deep")]
    TooDeep,
}
