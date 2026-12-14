//! Why an init segment cannot be read. Messages name the box and the rule,
//! never the bytes: a hostile segment is not echoed back.

/// Why [`crate::Init::parse`] gave up. A track whose codec oxrtc does not carry
/// is not an error: it is an [`crate::Entry::Unsupported`] entry beside the
/// tracks that are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InitError {
    /// Over [`crate::MAX_INIT_BYTES`].
    #[error("init segment of {len} bytes, over {max}")]
    TooLarge {
        /// Its length.
        len: usize,
        /// The bound.
        max: usize,
    },
    /// A box ends past its parent, or a field past its box.
    #[error("{0} ends early")]
    Short(&'static str),
    /// A box whose size cannot be: under its own header, or past the address space.
    #[error("{0} has an impossible size")]
    BoxSize(&'static str),
    /// A field that makes the box unreadable.
    #[error("{0}")]
    Bad(&'static str),
    /// Boxes nested over [`crate::MAX_DEPTH`] levels.
    #[error("boxes nested over {} levels", crate::MAX_DEPTH)]
    TooDeep,
    /// More tracks than [`crate::MAX_TRACKS`].
    #[error("over {} tracks", crate::MAX_TRACKS)]
    TooManyTracks,
    /// No `moov`.
    #[error("no moov box")]
    NoMoov,
    /// A `moov` without one readable `trak`.
    #[error("no track in moov")]
    NoTracks,
}
