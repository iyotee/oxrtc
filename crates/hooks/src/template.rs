//! The template language of a hook's URL, headers and body
//! (`docs/HOOKS.md`, "Templates").
//!
//! A template is parsed once, at load, into segments; a value is put in only
//! when an event is delivered ([`crate::render`]). Variables are written
//! `{name}`, `{name|filter}`, or in MediaMTX's spelling `$MTX_PATH`,
//! `${MTX_PATH}`, `$G1`..`$G9`, `$RTSP_PORT`, so that a line pasted from a
//! MediaMTX configuration works. `{{` writes a literal `{`; any other `{`
//! that does not open a variable is a literal too, which is what lets a JSON
//! body be written as it is.
//!
//! The rules that make a template safe to fill from an event, enforced when it
//! is read and not when an event arrives:
//!
//! * a URL template holds no variable in its scheme, host or port (a stream
//!   name can never choose where a hook goes);
//! * `|raw` is refused in a URL and in a header (a value cannot add a line or
//!   leave its component);
//! * a name the language does not know is an error that lists the ones it
//!   does; it never prints the template.

use thiserror::Error;

/// Most variables in one template.
pub const MAX_VARIABLES: usize = 32;
/// Longest URL template, in bytes.
pub const MAX_URL_BYTES: usize = 2048;
/// Longest body template, in bytes.
pub const MAX_BODY_BYTES: usize = 8 * 1024;
/// Longest header value template, in bytes.
pub const MAX_HEADER_BYTES: usize = 1024;

/// What a template is for: how a value is encoded when it is put in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// A URL: every value is percent-encoded.
    Url,
    /// A header value: control characters become spaces.
    Header,
    /// A JSON body: every value is JSON-escaped (`"{stream}"` is safe).
    Json,
    /// A form body: every value is form-encoded.
    Form,
    /// Any other body: values as they are.
    Text,
}

impl Context {
    /// The longest template of this use.
    #[must_use]
    pub const fn max_bytes(self) -> usize {
        match self {
            Context::Url => MAX_URL_BYTES,
            Context::Header => MAX_HEADER_BYTES,
            Context::Json | Context::Form | Context::Text => MAX_BODY_BYTES,
        }
    }
}

/// A value a template can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Var {
    /// The event's type (`reader.started`).
    Event,
    /// The event's id.
    EventId,
    /// RFC 3339.
    Time,
    /// Seconds since the epoch.
    TimeUnix,
    /// The per-process sequence number.
    Seq,
    /// `hooks.server_name`.
    Server,
    /// The stream's name (MediaMTX's path).
    Stream,
    /// A group of the stream pattern, 1 to 9.
    Group(u8),
    /// The query of the reader or source, redacted.
    Query,
    /// A source's type.
    SourceType,
    /// A source's id.
    SourceId,
    /// A reader's type, MediaMTX's string.
    ReaderType,
    /// A reader's id.
    ReaderId,
    /// A reader's kind, oxrtc's word.
    ReaderKind,
    /// The peer's `ip:port`.
    Remote,
    /// The peer's address.
    RemoteIp,
    /// The peer's user agent.
    UserAgent,
    /// A connection's type.
    ConnType,
    /// A connection's id.
    ConnId,
    /// The stream's tracks.
    Tracks,
    /// A recording segment's path.
    SegmentPath,
    /// A recording segment's duration, in seconds.
    SegmentDuration,
    /// A byte count.
    Bytes,
    /// A duration in milliseconds.
    DurationMs,
    /// An error's text.
    Error,
    /// The delivery attempt, from 1.
    Attempt,
    /// The port of the RTSP listener.
    RtspPort,
}

/// Names in oxrtc's spelling, in the order the documents list them.
const NAMES: &[(&str, Var)] = &[
    ("event", Var::Event),
    ("event_id", Var::EventId),
    ("time", Var::Time),
    ("time_unix", Var::TimeUnix),
    ("seq", Var::Seq),
    ("server", Var::Server),
    ("stream", Var::Stream),
    ("g1", Var::Group(1)),
    ("g2", Var::Group(2)),
    ("g3", Var::Group(3)),
    ("g4", Var::Group(4)),
    ("g5", Var::Group(5)),
    ("g6", Var::Group(6)),
    ("g7", Var::Group(7)),
    ("g8", Var::Group(8)),
    ("g9", Var::Group(9)),
    ("query", Var::Query),
    ("source_type", Var::SourceType),
    ("source_id", Var::SourceId),
    ("reader_type", Var::ReaderType),
    ("reader_id", Var::ReaderId),
    ("reader_kind", Var::ReaderKind),
    ("remote", Var::Remote),
    ("remote_ip", Var::RemoteIp),
    ("user_agent", Var::UserAgent),
    ("conn_type", Var::ConnType),
    ("conn_id", Var::ConnId),
    ("tracks", Var::Tracks),
    ("segment_path", Var::SegmentPath),
    ("segment_duration", Var::SegmentDuration),
    ("bytes", Var::Bytes),
    ("duration_ms", Var::DurationMs),
    ("error", Var::Error),
    ("attempt", Var::Attempt),
    ("rtsp_port", Var::RtspPort),
];

/// MediaMTX's spellings (the environment of its commands, `core/path.go`).
const MTX_NAMES: &[(&str, Var)] = &[
    ("MTX_PATH", Var::Stream),
    ("RTSP_PATH", Var::Stream),
    ("RTSP_PORT", Var::RtspPort),
    ("MTX_QUERY", Var::Query),
    ("MTX_SOURCE_TYPE", Var::SourceType),
    ("MTX_SOURCE_ID", Var::SourceId),
    ("MTX_READER_TYPE", Var::ReaderType),
    ("MTX_READER_ID", Var::ReaderId),
    ("MTX_CONN_TYPE", Var::ConnType),
    ("MTX_CONN_ID", Var::ConnId),
    ("MTX_SEGMENT_PATH", Var::SegmentPath),
    ("MTX_SEGMENT_DURATION", Var::SegmentDuration),
];

impl Var {
    /// The variable of an oxrtc-spelled name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Var> {
        NAMES.iter().find(|(n, _)| *n == name).map(|(_, var)| *var)
    }

    /// The variable of a MediaMTX-spelled name (`MTX_PATH`, `G1`).
    #[must_use]
    pub fn from_mtx(name: &str) -> Option<Var> {
        if let Some(digit) = name.strip_prefix('G').filter(|d| d.len() == 1).and_then(|d| d.bytes().next()) {
            return (b'1'..=b'9').contains(&digit).then(|| Var::Group(digit - b'0'));
        }
        MTX_NAMES.iter().find(|(n, _)| *n == name).map(|(_, var)| *var)
    }

    /// The oxrtc spelling.
    #[must_use]
    pub fn name(self) -> &'static str {
        NAMES.iter().find(|(_, var)| *var == self).map_or("", |(n, _)| n)
    }
}

/// Every name the language knows, in oxrtc's spelling.
pub fn known_names() -> impl Iterator<Item = &'static str> {
    NAMES.iter().map(|(name, _)| *name)
}

/// What a variable's value goes through before it is put in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    /// The context's own encoding.
    Context,
    /// As it is (refused in a URL and in a header).
    Raw,
    /// JSON-string escaped, whatever the context.
    Json,
    /// Percent-encoded, whatever the context.
    Url,
}

/// One piece of a parsed template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Segment {
    Text(String),
    Value {
        var: Var,
        filter: Filter,
        /// Written in MediaMTX's spelling: `$MTX_QUERY` is already
        /// `url.QueryEscape`d, as its environment holds it.
        mtx: bool,
    },
}

/// Why a template was refused. The text never holds the template.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TemplateError {
    /// Longer than its use allows.
    #[error("a template of more than {0} bytes")]
    TooLong(usize),
    /// More than [`MAX_VARIABLES`] variables.
    #[error("more than {MAX_VARIABLES} variables")]
    TooManyVariables,
    /// A name the language does not know; the known ones follow.
    #[error("unknown variable{}; the variables are {}", shown_name(.0), known_list())]
    Unknown(String),
    /// A filter other than `raw`, `json` or `url`.
    #[error("unknown filter (raw, json or url)")]
    UnknownFilter,
    /// `${` without its `}`.
    #[error("an unclosed `${{`")]
    Unclosed,
    /// `|raw` in a URL or a header.
    #[error("`|raw` is refused in a URL and in a header: a value could add a line or leave its place")]
    RawNotAllowed,
    /// A control character in the text of a header.
    #[error("a control character in a header")]
    ControlInHeader,
    /// A variable in the scheme, host or port of a URL.
    #[error("a variable in the scheme, host or port of a URL: the stream must not choose where a hook goes")]
    InAuthority,
}

/// ` `name``, when the name is short and made of name characters.
fn shown_name(name: &str) -> String {
    if !name.is_empty() && name.len() <= 32 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        format!(" `{name}`")
    } else {
        String::new()
    }
}

fn known_list() -> String {
    known_names().collect::<Vec<_>>().join(", ")
}

/// A parsed template.
#[derive(Clone, PartialEq, Eq)]
pub struct Template {
    pub(crate) segments: Vec<Segment>,
    context: Context,
}

/// Never prints the text: a URL carries a token, a body may.
impl std::fmt::Debug for Template {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Template({:?}, {} segments)", self.context, self.segments.len())
    }
}

impl Template {
    /// Reads a template for a use.
    ///
    /// # Errors
    /// See [`TemplateError`].
    pub fn parse(text: &str, context: Context) -> Result<Self, TemplateError> {
        if text.len() > context.max_bytes() {
            return Err(TemplateError::TooLong(context.max_bytes()));
        }
        if context == Context::Header && text.chars().any(char::is_control) {
            return Err(TemplateError::ControlInHeader);
        }
        let mut segments = Vec::new();
        let mut literal = String::new();
        let mut rest = text;
        let mut variables = 0usize;
        while let Some(at) = rest.find(['{', '$']) {
            literal.push_str(&rest[..at]);
            let tail = &rest[at..];
            if let Some(after) = tail.strip_prefix("{{") {
                literal.push('{');
                rest = after;
                continue;
            }
            let taken = if tail.starts_with('{') { braced(tail)? } else { dollar(tail)? };
            match taken {
                Taken::Literal(len) => {
                    literal.push_str(&tail[..len]);
                    rest = &tail[len..];
                }
                Taken::Value { var, filter, mtx, len } => {
                    if filter == Filter::Raw && matches!(context, Context::Url | Context::Header) {
                        return Err(TemplateError::RawNotAllowed);
                    }
                    variables += 1;
                    if variables > MAX_VARIABLES {
                        return Err(TemplateError::TooManyVariables);
                    }
                    if !literal.is_empty() {
                        segments.push(Segment::Text(std::mem::take(&mut literal)));
                    }
                    segments.push(Segment::Value { var, filter, mtx });
                    rest = &tail[len..];
                }
            }
        }
        literal.push_str(rest);
        if !literal.is_empty() {
            segments.push(Segment::Text(literal));
        }
        let template = Self { segments, context };
        if context == Context::Url {
            template.check_authority()?;
        }
        Ok(template)
    }

    /// The use the template was read for.
    #[must_use]
    pub fn context(&self) -> Context {
        self.context
    }

    /// Whether the template holds no variable.
    #[must_use]
    pub fn is_static(&self) -> bool {
        self.segments.iter().all(|s| matches!(s, Segment::Text(_)))
    }

    /// The variables it holds, in order of appearance.
    pub fn variables(&self) -> impl Iterator<Item = Var> + '_ {
        self.segments.iter().filter_map(|s| match s {
            Segment::Value { var, .. } => Some(*var),
            Segment::Text(_) => None,
        })
    }

    /// No variable before the end of the authority: the first `/`, `?` or `#`
    /// after the scheme.
    fn check_authority(&self) -> Result<(), TemplateError> {
        let mut in_authority = false;
        let mut seen_scheme = false;
        for segment in &self.segments {
            match segment {
                Segment::Value { .. } if !seen_scheme || in_authority => return Err(TemplateError::InAuthority),
                Segment::Value { .. } => {}
                Segment::Text(text) => {
                    let mut text = text.as_str();
                    if !seen_scheme {
                        // The scheme is written whole in the first literal.
                        let Some(at) = text.find("://") else {
                            return if self.is_static() { Ok(()) } else { Err(TemplateError::InAuthority) };
                        };
                        seen_scheme = true;
                        in_authority = true;
                        text = &text[at + 3..];
                    }
                    if in_authority && text.contains(['/', '?', '#']) {
                        in_authority = false;
                    }
                }
            }
        }
        Ok(())
    }
}

enum Taken {
    /// Not a variable: this many bytes of literal text.
    Literal(usize),
    Value {
        var: Var,
        filter: Filter,
        mtx: bool,
        len: usize,
    },
}

/// `{name}` or `{name|filter}` at the start of `tail`; one byte of literal
/// for a `{` that opens nothing.
fn braced(tail: &str) -> Result<Taken, TemplateError> {
    let Some(close) = tail.find('}') else { return Ok(Taken::Literal(1)) };
    let inside = &tail[1..close];
    let (name, filter) = match inside.split_once('|') {
        Some((name, filter)) => (name, Some(filter)),
        None => (inside, None),
    };
    let is_name = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !is_name {
        return Ok(Taken::Literal(1));
    }
    let var = Var::from_name(name).ok_or_else(|| TemplateError::Unknown(name.to_owned()))?;
    let filter = match filter {
        None => Filter::Context,
        Some("raw") => Filter::Raw,
        Some("json") => Filter::Json,
        Some("url") => Filter::Url,
        Some(_) => return Err(TemplateError::UnknownFilter),
    };
    Ok(Taken::Value { var, filter, mtx: false, len: close + 1 })
}

/// `$NAME`, `${NAME}`, `$G1` at the start of `tail`.
fn dollar(tail: &str) -> Result<Taken, TemplateError> {
    let after = &tail[1..];
    let (braced, body) = match after.strip_prefix('{') {
        Some(body) => (true, body),
        None => (false, after),
    };
    let end =
        body.bytes().position(|b| !(b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')).unwrap_or(body.len());
    let name = &body[..end];
    let prefix = usize::from(braced) + 1;
    let (name, used) =
        if !braced && name.len() > 1 && name.starts_with('G') && name.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
        {
            // `$G1` then whatever follows: one digit names the group.
            (&name[..2], 2)
        } else {
            (name, end)
        };
    if let Some(var) = Var::from_mtx(name) {
        let len = if braced {
            if body.as_bytes().get(end) != Some(&b'}') {
                return Err(TemplateError::Unclosed);
            }
            prefix + end + 1
        } else {
            prefix + used
        };
        return Ok(Taken::Value { var, filter: Filter::Context, mtx: true, len });
    }
    if name.starts_with("MTX_") || name.starts_with("RTSP_") {
        return Err(TemplateError::Unknown(name.to_owned()));
    }
    Ok(Taken::Literal(1))
}

#[cfg(test)]
#[path = "template_tests.rs"]
mod tests;
