//! The names a client may publish under, who maps a path to a stream, and
//! what each protocol is allowed to open.

use std::fmt;
use std::str::FromStr;

use crate::paths::is_plain_name;

/// What a name may not start with: the namespace of the one-time
/// publication paths of the server's own transcoders (`_publish/<token>`).
/// A client never publishes into it, whatever the policy.
pub const RESERVED_PREFIX: &str = "_publish";

/// Why a name was refused for publishing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameRefusal {
    /// Not 1 to 128 characters of `A-Z a-z 0-9 _ . -` (the rule of every
    /// stream name: no slash, no space, no `..` to climb out of a directory).
    Invalid,
    /// Begins with a dot: `.`, `..`, `.hidden`. A name is a file name for a
    /// recorder, and a path segment for an address.
    LeadingDot,
    /// Begins with [`RESERVED_PREFIX`].
    Reserved,
}

impl fmt::Display for NameRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid stream name (1 to 128 characters of A-Z a-z 0-9 _ . -)",
            Self::LeadingDot => "a stream name does not begin with a dot",
            Self::Reserved => "this name is reserved",
        })
    }
}

/// Checks a name a client chose: the plain rule ([`is_plain_name`]: the
/// narrower one, a stream name that is also a file name), no leading dot,
/// nothing in the reserved namespace. The wider rule of a configured stream
/// ([`crate::paths::StreamName`]) is not a publisher's: a path a client
/// creates gets MediaMTX's grammar when the paths programme's publisher step
/// (PC5) takes this over.
pub fn validate_publish_name(name: &str) -> Result<(), NameRefusal> {
    if !is_plain_name(name) {
        return Err(NameRefusal::Invalid);
    }
    if name.starts_with('.') {
        return Err(NameRefusal::LeadingDot);
    }
    if name.starts_with(RESERVED_PREFIX) {
        return Err(NameRefusal::Reserved);
    }
    Ok(())
}

/// What a protocol may do when a client asks to publish.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PublishPolicy {
    /// Nothing: every publication is refused. What opens the server stays off
    /// until the file turns it on.
    #[default]
    Off,
    /// Into the streams that exist, and only those.
    Streams,
    /// Into any name that passes the rules: the stream is made when the
    /// client arrives (within the hub's stream bound) and removed when it
    /// leaves, unless a file entry made it meanwhile.
    Any,
}

impl PublishPolicy {
    /// Its name in a configuration file.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Streams => "streams",
            Self::Any => "any",
        }
    }
}

impl FromStr for PublishPolicy {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "off" => Ok(Self::Off),
            "streams" => Ok(Self::Streams),
            "any" => Ok(Self::Any),
            other => Err(format!("unknown publish policy {other:?} (off, streams or any)")),
        }
    }
}

/// What a path a client named means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The stream it names.
    pub stream: String,
    /// The sources a stream made for this publication gets besides the
    /// publisher (a pattern's template: a recording, a transcode), in the
    /// order given and before it. Only used when the stream is made, under
    /// [`PublishPolicy::Any`].
    pub sources: Vec<String>,
}

impl Resolved {
    /// The stream named `stream`, with no other source.
    pub fn stream(stream: impl Into<String>) -> Self {
        Self { stream: stream.into(), sources: Vec::new() }
    }
}

/// Turns the path a client named into a stream. The default ([`ByName`]) is
/// the path itself; a lane that matches paths against patterns, or maps a
/// directory of names onto one stream, plugs in here.
pub trait PathResolver: Send + Sync + 'static {
    /// The stream `requested` names, or `None` when it names none. What
    /// comes back is checked again as any name is ([`validate_publish_name`]).
    fn resolve(&self, requested: &str) -> Option<Resolved>;
}

/// The path is the stream's name.
#[derive(Debug, Clone, Copy, Default)]
pub struct ByName;

impl PathResolver for ByName {
    fn resolve(&self, requested: &str) -> Option<Resolved> {
        Some(Resolved::stream(requested))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_publish_name_follows_the_stream_name_rule_and_two_more() {
        for ok in ["cam", "cam_1", "cam-1.hd", "Camera1", "a", "_x", &"a".repeat(128)] {
            assert_eq!(validate_publish_name(ok), Ok(()), "{ok}");
        }
        for (bad, why) in [
            ("", NameRefusal::Invalid),
            (&"a".repeat(129)[..], NameRefusal::Invalid),
            ("a/b", NameRefusal::Invalid),
            ("a b", NameRefusal::Invalid),
            ("a\\b", NameRefusal::Invalid),
            ("a?b", NameRefusal::Invalid),
            ("a#h264", NameRefusal::Invalid),
            ("caf\u{e9}", NameRefusal::Invalid),
            ("a\0", NameRefusal::Invalid),
            ("a%2fb", NameRefusal::Invalid),
            (".", NameRefusal::LeadingDot),
            ("..", NameRefusal::LeadingDot),
            (".hidden", NameRefusal::LeadingDot),
            ("_publish", NameRefusal::Reserved),
            ("_publish/0123", NameRefusal::Invalid),
            ("_publish-0123", NameRefusal::Reserved),
            ("_publishers", NameRefusal::Reserved),
        ] {
            assert_eq!(validate_publish_name(bad), Err(why), "{bad:?}");
        }
    }

    #[test]
    fn a_policy_is_read_from_its_name_and_nothing_else() {
        for policy in [PublishPolicy::Off, PublishPolicy::Streams, PublishPolicy::Any] {
            assert_eq!(policy.as_str().parse(), Ok(policy));
        }
        for bad in ["", "Any", "on", "true", "all", " streams"] {
            assert!(bad.parse::<PublishPolicy>().is_err(), "{bad:?}");
        }
        assert_eq!(PublishPolicy::default(), PublishPolicy::Off);
    }

    proptest::proptest! {
        #[test]
        fn no_name_passes_that_could_leave_its_place(name in ".{0,200}") {
            if validate_publish_name(&name).is_ok() {
                proptest::prop_assert!(!name.is_empty() && name.len() <= 128);
                proptest::prop_assert!(!name.contains(['/', '\\', '\0', ' ', '?', '#', '%', ':']));
                proptest::prop_assert!(!name.starts_with('.') && !name.starts_with(RESERVED_PREFIX));
            }
        }
    }
}
