//! The names of streams: the one a configuration or the API gives
//! ([`StreamName`]) and the one a client chooses by reading or publishing
//! ([`ClientPathName`]), decision D(A) of the paths programme.
//!
//! The two layers exist because a configured name and a name a client chose
//! are not the same risk. An operator's name has go2rtc's freedom (`a/b`,
//! `a b`, `ü`, `x:y` all work there, measured). A name a client makes is what
//! a pattern instantiates, so it is also what recording file names, forward
//! destinations and source URLs are built from: it has MediaMTX's grammar
//! (`0-9 a-z A-Z _ - / .`), so a client can never put a character there that
//! means something to a file system, a URL or a source option.

use std::borrow::Borrow;
use std::fmt;
use std::ops::Deref;

/// Longest [`StreamName`], in bytes.
pub const MAX_STREAM_NAME_LEN: usize = 256;
/// Longest [`ClientPathName`], in bytes.
pub const MAX_CLIENT_PATH_LEN: usize = 256;
/// The namespace of the one-time publication paths of the server's own
/// transcoders (`_publish/<token>`): no name begins with it.
pub const RESERVED_PREFIX: &str = "_publish";
/// Longest name of the plain rule ([`is_plain_name`]).
pub const MAX_PLAIN_NAME_LEN: usize = 128;

/// Why a name was refused. The text never contains the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    /// No bytes.
    #[error("a name is not empty")]
    Empty,
    /// More than 256 bytes.
    #[error("a name is at most {MAX_STREAM_NAME_LEN} bytes")]
    TooLong,
    /// A control character (C0, DEL, C1, line and paragraph separators).
    #[error("a name holds no control character")]
    Control,
    /// `?`, `#` or `\`: the characters that end a path, start an option or
    /// mean another thing on a file system.
    #[error("a name holds no `?`, `#` or `\\`")]
    Forbidden,
    /// `://`: a name that is a URL. A name is echoed in every response and log
    /// line; a URL with a password in it would be printed there as written.
    #[error("a name holds no `://`")]
    UrlLike,
    /// A slash first or last.
    #[error("a name neither begins nor ends with `/`")]
    EdgeSlash,
    /// A segment that is `.` or `..`.
    #[error("a name has no `.` or `..` segment")]
    DotSegment,
    /// In the namespace of the server's own transcoders.
    #[error("this name is reserved")]
    Reserved,
    /// A character outside `0-9 a-z A-Z _ - / .` where a client chose.
    #[error("a path a client makes holds only letters, digits, `_`, `-`, `.` and `/`")]
    NotClientGrammar,
}

/// Whether `name` is in the reserved namespace: `_publish` itself and
/// `_publish/...`.
pub fn is_reserved(name: &str) -> bool {
    name.strip_prefix(RESERVED_PREFIX).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The structure every name shares: length, edges, segments, namespace.
fn check_shape(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.len() > MAX_STREAM_NAME_LEN {
        return Err(NameError::TooLong);
    }
    if name.starts_with('/') || name.ends_with('/') {
        return Err(NameError::EdgeSlash);
    }
    // An empty segment (`a//b`) is a name on MediaMTX (measured), and so here.
    if name.split('/').any(|segment| matches!(segment, "." | "..")) {
        return Err(NameError::DotSegment);
    }
    if is_reserved(name) {
        return Err(NameError::Reserved);
    }
    Ok(())
}

/// Checks a configured stream name: 1 to 256 bytes of UTF-8, no control
/// character, no `?`, `#` or `\`, no `://`, no leading or trailing `/`, no `.`
/// or `..` segment, nothing in the reserved namespace. `:`, space, accented
/// letters and case are kept as written.
pub fn validate_stream_name(name: &str) -> Result<(), NameError> {
    // The order of the checks is the order of the messages an operator wants:
    // a bad character before a bad shape.
    if name.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err(NameError::Control);
    }
    if name.contains(['?', '#', '\\']) {
        return Err(NameError::Forbidden);
    }
    if name.contains("://") {
        return Err(NameError::UrlLike);
    }
    check_shape(name)
}

/// Checks a name a client chose: [`validate_stream_name`]'s shape, in
/// MediaMTX's grammar (`0-9 a-z A-Z _ - / .`), at most 256 bytes.
pub fn validate_client_path(name: &str) -> Result<(), NameError> {
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'/' | b'.')) {
        return Err(NameError::NotClientGrammar);
    }
    check_shape(name)
}

/// The plain rule: 1 to 128 of `A-Z a-z 0-9 _ . -`. It is the rule of a name
/// that becomes a file name or a single path segment as it is (the recorder's
/// trees, the names a client may publish under): a stream the hub accepts
/// under [`validate_stream_name`] may not be one of these.
pub fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PLAIN_NAME_LEN
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

macro_rules! name_type {
    ($(#[$doc:meta])* $name:ident, $check:path) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// Checks `text` and keeps it as written.
            pub fn parse(text: &str) -> Result<Self, NameError> {
                $check(text)?;
                Ok(Self(text.to_owned()))
            }

            /// The name.
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// The name, owned.
            pub fn into_string(self) -> String {
                self.0
            }
        }

        impl Deref for $name {
            type Target = str;

            fn deref(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(&self.0, f)
            }
        }

        impl std::str::FromStr for $name {
            type Err = NameError;

            fn from_str(text: &str) -> Result<Self, NameError> {
                Self::parse(text)
            }
        }
    };
}

name_type!(
    /// The name of a stream an operator or the API gave (go2rtc's freedom).
    StreamName,
    validate_stream_name
);
name_type!(
    /// The name of a path a client created by reading or publishing, in
    /// MediaMTX's grammar. Every one is also a [`StreamName`].
    ClientPathName,
    validate_client_path
);

impl From<ClientPathName> for StreamName {
    fn from(name: ClientPathName) -> Self {
        Self(name.0)
    }
}

#[cfg(test)]
#[path = "name_tests.rs"]
mod tests;
