//! A bounded pull parser over `&[u8]`: the camera and client answers this
//! crate reads are SOAP-over-HTTP or SOAP-over-UDP bodies, never anything
//! this parser must trust beyond its bounds. UTF-8 is read directly;
//! ISO-8859-1 is read when the XML declaration names it (cameras send
//! both); UTF-16 is refused with a named error rather than silently
//! misread. There is no DOCTYPE support of any kind: a `<!DOCTYPE` is
//! refused outright, so no external entity and no entity expansion
//! ("billion laughs") can ever run.
//!
//! Namespaces are resolved by a prefix stack, so that `SOAP-ENV`, `s`,
//! `env`, `soap-env`, `MC1`, `ns0` and a default namespace all read as the
//! same [`QName`] (compared by resolved URI and local name, never by the
//! prefix a camera happened to pick).

use thiserror::Error;

/// Bounds enforced while reading: every one of them is hit by a test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The whole document, in bytes.
    pub max_bytes: usize,
    /// Element nesting.
    pub max_depth: usize,
    /// Attributes on one start tag.
    pub max_attrs: usize,
    /// A name (element or attribute), in bytes.
    pub max_name: usize,
    /// A single text or attribute-value run, in bytes once decoded.
    pub max_text: usize,
    /// Events read from one document.
    pub max_events: usize,
}

impl Limits {
    /// The bounds this plan names: 1 MiB, depth 64, 64 attributes, a 256-byte
    /// name, 64 KiB of text and 100000 events.
    pub const DEFAULT: Limits = Limits {
        max_bytes: 1024 * 1024,
        max_depth: 64,
        max_attrs: 64,
        max_name: 256,
        max_text: 64 * 1024,
        max_events: 100_000,
    };
}

impl Default for Limits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Everything this reader refuses or cannot carry.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Error {
    /// `max_bytes`.
    #[error("the document is {0} bytes, over the {1}-byte limit")]
    TooLarge(usize, usize),
    /// `max_depth`.
    #[error("nesting is {0} deep, over the {1} limit")]
    TooDeep(usize, usize),
    /// `max_attrs`.
    #[error("a start tag has {0} attributes, over the {1} limit")]
    TooManyAttrs(usize, usize),
    /// `max_name`.
    #[error("a name is {0} bytes, over the {1}-byte limit")]
    NameTooLong(usize, usize),
    /// `max_text`.
    #[error("a text run is {0} bytes, over the {1}-byte limit")]
    TextTooLong(usize, usize),
    /// `max_events`.
    #[error("the document holds more than {0} events")]
    TooManyEvents(usize),
    /// A node bound a caller gave `tree` was hit.
    #[error("the tree holds more than {0} nodes")]
    TooManyNodes(usize),
    /// `<!DOCTYPE`, in any case: no external entity and no entity expansion
    /// can exist if none is ever read.
    #[error("a DOCTYPE is refused")]
    DoctypeRefused,
    /// A UTF-16 byte-order mark, or an `encoding="UTF-16"` declaration.
    #[error("UTF-16 is not read")]
    Utf16NotSupported,
    /// The document is declared (or assumed) UTF-8 and is not valid UTF-8.
    #[error("the document is not valid UTF-8")]
    InvalidUtf8,
    /// An `encoding=` this parser does not know.
    #[error("an unknown encoding: {0}")]
    UnknownEncoding(String),
    /// Anything else that does not parse as XML.
    #[error("malformed XML: {0}")]
    Malformed(&'static str),
    /// An end tag whose name does not match the start tag it closes.
    #[error("an end tag does not match its start tag")]
    Mismatched,
    /// An end tag with nothing open, or a document that ends with elements
    /// still open.
    #[error("an end tag with no matching start, or a document left open")]
    Unbalanced,
}

/// The encoding read from the XML declaration, or assumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Latin1,
}

/// A name resolved to its namespace URI (never its prefix): two elements
/// read with different prefixes for the same URI compare equal.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct QName {
    /// The namespace URI, when one was declared (`xmlns` or `xmlns:<prefix>`
    /// in scope); `None` for a name with no prefix and no default namespace.
    pub ns: Option<String>,
    /// The local name, without its prefix.
    pub local: String,
}

impl QName {
    /// A name with no namespace.
    pub fn local(local: impl Into<String>) -> Self {
        QName { ns: None, local: local.into() }
    }

    /// A name in `ns`.
    pub fn new(ns: impl Into<String>, local: impl Into<String>) -> Self {
        QName { ns: Some(ns.into()), local: local.into() }
    }

    /// Whether this name is `local` in `ns`.
    pub fn is(&self, ns: &str, local: &str) -> bool {
        self.ns.as_deref() == Some(ns) && self.local == local
    }
}

/// One step of the pull parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A start tag, with its namespace-resolved name and its non-`xmlns`
    /// attributes (also namespace-resolved).
    Start {
        /// The element's namespace-resolved name.
        name: QName,
        /// Its attributes, `xmlns` declarations left out.
        attrs: Vec<(QName, String)>,
        /// The namespace declarations this tag itself makes, as `(prefix,
        /// uri)` (`""` for the default namespace): what a value that is a
        /// qualified name in its text (WS-Discovery's `Types`) is read against.
        decls: Vec<(String, String)>,
    },
    /// An end tag, with the name its matching start tag resolved to.
    End {
        /// The name the matching start tag resolved to.
        name: QName,
    },
    /// A run of character data (entities and numeric references already
    /// decoded; CDATA content taken literally). Whitespace-only runs
    /// (indentation between tags) are not filtered out: a caller building a
    /// [`crate::tree`] decides what to keep.
    Text(String),
}

/// One namespace scope: the prefixes (`""` for the default namespace)
/// declared on one start tag, and still bound while it is open.
type Scope = Vec<(String, String)>;

/// A pull parser over a whole document already in memory.
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    limits: Limits,
    encoding: Encoding,
    events: usize,
    scopes: Vec<Scope>,
    stack: Vec<QName>,
    /// An empty-element tag (`<a/>`) has just been returned as a `Start`: its
    /// `End` is owed before anything else is read.
    owes_end: bool,
}

impl<'a> Reader<'a> {
    /// A reader over `data`, bounded by `limits`. Rejects a document over
    /// `limits.max_bytes`, one with a byte-order mark or a declared encoding
    /// of UTF-16, and one with a `<!DOCTYPE` anywhere in it.
    pub fn new(data: &'a [u8], limits: Limits) -> Result<Self, Error> {
        if data.len() > limits.max_bytes {
            return Err(Error::TooLarge(data.len(), limits.max_bytes));
        }
        if data.starts_with(&[0xFE, 0xFF]) || data.starts_with(&[0xFF, 0xFE]) {
            return Err(Error::Utf16NotSupported);
        }
        if contains(data, b"<!DOCTYPE") || contains(data, b"<!doctype") {
            return Err(Error::DoctypeRefused);
        }
        let encoding = declared_encoding(data)?;
        if encoding == Encoding::Utf8 && std::str::from_utf8(data).is_err() {
            return Err(Error::InvalidUtf8);
        }
        Ok(Reader { data, pos: 0, limits, encoding, events: 0, scopes: Vec::new(), stack: Vec::new(), owes_end: false })
    }

    /// The bytes not yet read.
    fn rest(&self) -> &'a [u8] {
        self.data.get(self.pos..).unwrap_or(&[])
    }

    fn bump_event(&mut self) -> Result<(), Error> {
        self.events += 1;
        if self.events > self.limits.max_events {
            return Err(Error::TooManyEvents(self.limits.max_events));
        }
        Ok(())
    }

    fn decode(&self, raw: &[u8]) -> Result<String, Error> {
        match self.encoding {
            Encoding::Utf8 => std::str::from_utf8(raw).map(str::to_string).map_err(|_| Error::InvalidUtf8),
            Encoding::Latin1 => Ok(raw.iter().map(|&b| b as char).collect()),
        }
    }

    fn text_of(&self, raw: &[u8]) -> Result<String, Error> {
        let decoded = self.decode(raw)?;
        self.unescape_bounded(&decoded)
    }

    /// `s`, already in Unicode (sliced from a tag's already-decoded text),
    /// with its entities resolved and its length checked.
    fn unescape_bounded(&self, s: &str) -> Result<String, Error> {
        let text = unescape(s)?;
        if text.len() > self.limits.max_text {
            return Err(Error::TextTooLong(text.len(), self.limits.max_text));
        }
        Ok(text)
    }

    /// Resolve `prefix` (the empty string for the default namespace) against
    /// the open scopes, innermost first. `xml` is always bound, as the XML
    /// specification itself binds it, with no declaration needed.
    fn resolve(&self, prefix: &str) -> Option<String> {
        if prefix == "xml" {
            return Some("http://www.w3.org/XML/1998/namespace".to_string());
        }
        for scope in self.scopes.iter().rev() {
            if let Some((_, uri)) = scope.iter().find(|(p, _)| p == prefix) {
                return Some(uri.clone());
            }
        }
        None
    }

    fn split_name(name: &str) -> (&str, &str) {
        match name.split_once(':') {
            Some((prefix, local)) => (prefix, local),
            None => ("", name),
        }
    }

    /// The next event, or `None` at the end of the document. Fallible, so it
    /// is not an `Iterator`: the name is the one every pull parser uses.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Event>, Error> {
        if self.owes_end {
            self.owes_end = false;
            let name = self.stack.pop().ok_or(Error::Unbalanced)?;
            self.scopes.pop();
            self.bump_event()?;
            return Ok(Some(Event::End { name }));
        }
        loop {
            let rest = self.rest();
            if rest.is_empty() {
                if !self.stack.is_empty() {
                    return Err(Error::Unbalanced);
                }
                return Ok(None);
            }
            let Some(&first) = rest.first() else { return Ok(None) };
            if first != b'<' {
                let end = rest.iter().position(|&b| b == b'<').unwrap_or(rest.len());
                let raw = rest.get(..end).unwrap_or(&[]);
                self.pos += end;
                if raw.is_empty() {
                    continue;
                }
                let text = self.text_of(raw)?;
                if text.is_empty() {
                    continue;
                }
                self.bump_event()?;
                return Ok(Some(Event::Text(text)));
            }
            if rest.starts_with(b"<!--") {
                self.skip_until(b"-->")?;
                continue;
            }
            if rest.starts_with(b"<![CDATA[") {
                let text = self.read_cdata()?;
                if text.is_empty() {
                    continue;
                }
                self.bump_event()?;
                return Ok(Some(Event::Text(text)));
            }
            if rest.starts_with(b"<!DOCTYPE") || rest.starts_with(b"<!doctype") {
                return Err(Error::DoctypeRefused);
            }
            if rest.starts_with(b"<?") {
                self.skip_until(b"?>")?;
                continue;
            }
            if rest.starts_with(b"</") {
                return self.read_end().map(Some);
            }
            return self.read_start().map(Some);
        }
    }

    fn skip_until(&mut self, close: &[u8]) -> Result<(), Error> {
        let rest = self.rest();
        let at = find(rest, close).ok_or(Error::Malformed("unterminated comment or instruction"))?;
        self.pos += at + close.len();
        Ok(())
    }

    fn read_cdata(&mut self) -> Result<String, Error> {
        let rest = self.rest();
        let open = b"<![CDATA[";
        let body = rest.get(open.len()..).ok_or(Error::Malformed("unterminated CDATA"))?;
        let at = find(body, b"]]>").ok_or(Error::Malformed("unterminated CDATA"))?;
        let raw = body.get(..at).ok_or(Error::Malformed("unterminated CDATA"))?;
        self.pos += open.len() + at + 3;
        let text = self.decode(raw)?;
        if text.len() > self.limits.max_text {
            return Err(Error::TextTooLong(text.len(), self.limits.max_text));
        }
        Ok(text)
    }

    fn read_end(&mut self) -> Result<Event, Error> {
        let rest = self.rest();
        let at = find(rest, b">").ok_or(Error::Malformed("unterminated end tag"))?;
        let inner = rest.get(2..at).ok_or(Error::Malformed("end tag"))?;
        self.pos += at + 1;
        let raw_name = self.decode(inner)?;
        let raw_name = raw_name.trim();
        if raw_name.len() > self.limits.max_name {
            return Err(Error::NameTooLong(raw_name.len(), self.limits.max_name));
        }
        let top = self.stack.pop().ok_or(Error::Unbalanced)?;
        let (prefix, local) = Self::split_name(raw_name);
        if local != top.local {
            return Err(Error::Mismatched);
        }
        let ns = self.resolve(prefix);
        if ns != top.ns {
            return Err(Error::Mismatched);
        }
        self.scopes.pop();
        self.bump_event()?;
        Ok(Event::End { name: top })
    }

    fn read_start(&mut self) -> Result<Event, Error> {
        if self.stack.len() >= self.limits.max_depth {
            return Err(Error::TooDeep(self.stack.len() + 1, self.limits.max_depth));
        }
        let rest = self.rest();
        let at = find_tag_end(rest).ok_or(Error::Malformed("unterminated start tag"))?;
        let empty = rest.get(at.wrapping_sub(1)..at) == Some(b"/");
        let head_end = if empty { at.saturating_sub(1) } else { at };
        let inner = rest.get(1..head_end).ok_or(Error::Malformed("start tag"))?;
        self.pos += at + 1;

        let decoded = self.decode(inner)?;
        let (raw_name, attr_text) = match decoded.find(|c: char| c.is_whitespace()) {
            Some(i) => {
                let name = decoded.get(..i).unwrap_or("");
                let rest = decoded.get(i..).unwrap_or("");
                (name, rest)
            }
            None => (decoded.as_str(), ""),
        };
        if raw_name.len() > self.limits.max_name {
            return Err(Error::NameTooLong(raw_name.len(), self.limits.max_name));
        }
        let raw_attrs = parse_attrs(attr_text, self.limits.max_attrs, self.limits.max_name)?;

        // A new scope: the xmlns declarations of this tag, bound before the
        // tag's own name and its other attributes are resolved (they too see
        // their own tag's declarations).
        let mut scope: Scope = Vec::new();
        for (raw, value) in &raw_attrs {
            if raw == "xmlns" {
                scope.push((String::new(), unescape(value)?));
            } else if let Some(prefix) = raw.strip_prefix("xmlns:") {
                scope.push((prefix.to_string(), unescape(value)?));
            }
        }
        self.scopes.push(scope);

        let (prefix, local) = Self::split_name(raw_name);
        let ns = self.resolve(prefix);
        if !prefix.is_empty() && ns.is_none() {
            self.scopes.pop();
            return Err(Error::Malformed("an unbound namespace prefix"));
        }
        let name = QName { ns, local: local.to_string() };

        let mut attrs = Vec::with_capacity(raw_attrs.len());
        for (raw, value) in raw_attrs {
            if raw == "xmlns" || raw.starts_with("xmlns:") {
                continue;
            }
            let (aprefix, alocal) = Self::split_name(&raw);
            let ans = if aprefix.is_empty() { None } else { self.resolve(aprefix) };
            if !aprefix.is_empty() && ans.is_none() {
                self.scopes.pop();
                return Err(Error::Malformed("an unbound attribute namespace prefix"));
            }
            let text = self.unescape_bounded(&value)?;
            attrs.push((QName { ns: ans, local: alocal.to_string() }, text));
        }

        self.bump_event()?;
        self.stack.push(name.clone());
        self.owes_end = empty;
        let decls = self.scopes.last().cloned().unwrap_or_default();
        Ok(Event::Start { name, attrs, decls })
    }
}

/// Whether `needle` occurs anywhere in `haystack`.
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    find(haystack, needle).is_some()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The index of the `>` that closes a start (or empty) tag beginning at
/// `rest[0]` (`<`), skipping any `>` inside a single- or double-quoted
/// attribute value (XML allows a literal `>` there; only `<` and `&` must be
/// escaped in content).
fn find_tag_end(rest: &[u8]) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, &b) in rest.iter().enumerate().skip(1) {
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    return Some(i);
                }
            }
        }
    }
    None
}

/// The encoding named by a leading `<?xml ... encoding="..." ?>`, or UTF-8
/// when there is none or it names none.
fn declared_encoding(data: &[u8]) -> Result<Encoding, Error> {
    if !data.starts_with(b"<?xml") {
        return Ok(Encoding::Utf8);
    }
    let Some(end) = find(data, b"?>") else {
        return Ok(Encoding::Utf8);
    };
    let decl = data.get(..end).unwrap_or(&[]);
    let decl = std::str::from_utf8(decl).map_err(|_| Error::InvalidUtf8)?;
    let Some(at) = decl.find("encoding") else {
        return Ok(Encoding::Utf8);
    };
    let after = decl.get(at + "encoding".len()..).unwrap_or("");
    let after = after.trim_start();
    let after = after.strip_prefix('=').unwrap_or(after).trim_start();
    let quote = after.chars().next();
    let Some(quote) = quote.filter(|c| *c == '"' || *c == '\'') else {
        return Ok(Encoding::Utf8);
    };
    let body = after.get(1..).unwrap_or("");
    let Some(close) = body.find(quote) else {
        return Ok(Encoding::Utf8);
    };
    let value = body.get(..close).unwrap_or("");
    match value.to_ascii_lowercase().as_str() {
        "utf-8" | "utf8" => Ok(Encoding::Utf8),
        "iso-8859-1" | "latin1" | "latin-1" | "iso8859-1" => Ok(Encoding::Latin1),
        "utf-16" | "utf-16le" | "utf-16be" | "utf16" => Err(Error::Utf16NotSupported),
        other => Err(Error::UnknownEncoding(other.to_string())),
    }
}

/// `text` (already in Unicode, not yet unescaped) with the five predefined
/// entities and numeric references (`&#NNN;`, `&#xHH;`) replaced.
fn unescape(text: &str) -> Result<String, Error> {
    if !text.contains('&') {
        return Ok(text.to_string());
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let bytes_len = text.len();
    while i < bytes_len {
        let rest = text.get(i..).unwrap_or("");
        let Some(c) = rest.chars().next() else { break };
        if c != '&' {
            out.push(c);
            i += c.len_utf8();
            continue;
        }
        let semi = rest.find(';').ok_or(Error::Malformed("an unterminated entity"))?;
        let entity = rest.get(1..semi).ok_or(Error::Malformed("an entity"))?;
        let resolved = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let hex = entity.get(2..).ok_or(Error::Malformed("a numeric reference"))?;
                let code = u32::from_str_radix(hex, 16).map_err(|_| Error::Malformed("a numeric reference"))?;
                char::from_u32(code).ok_or(Error::Malformed("a numeric reference"))?
            }
            _ if entity.starts_with('#') => {
                let dec = entity.get(1..).ok_or(Error::Malformed("a numeric reference"))?;
                let code: u32 = dec.parse().map_err(|_| Error::Malformed("a numeric reference"))?;
                char::from_u32(code).ok_or(Error::Malformed("a numeric reference"))?
            }
            _ => return Err(Error::Malformed("an unknown entity")),
        };
        out.push(resolved);
        i += semi + 1;
    }
    Ok(out)
}

/// The attributes of a start tag's text after its name, each a raw
/// (possibly prefixed) name and its raw (unescaped) value. Bounded by
/// `max_attrs` and `max_name`.
fn parse_attrs(text: &str, max_attrs: usize, max_name: usize) -> Result<Vec<(String, String)>, Error> {
    let mut attrs = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let name_end = rest.find(['=', ' ', '\t', '\r', '\n']).unwrap_or(rest.len());
        let name = rest.get(..name_end).unwrap_or("");
        if name.is_empty() {
            return Err(Error::Malformed("an attribute with no name"));
        }
        if name.len() > max_name {
            return Err(Error::NameTooLong(name.len(), max_name));
        }
        rest = rest.get(name_end..).unwrap_or("").trim_start();
        rest = rest.strip_prefix('=').ok_or(Error::Malformed("an attribute with no value"))?.trim_start();
        let quote = rest
            .chars()
            .next()
            .filter(|c| *c == '"' || *c == '\'')
            .ok_or(Error::Malformed("an unquoted attribute value"))?;
        rest = rest.get(1..).unwrap_or("");
        let close = rest.find(quote).ok_or(Error::Malformed("an unterminated attribute value"))?;
        let value = rest.get(..close).unwrap_or("");
        attrs.push((name.to_string(), value.to_string()));
        if attrs.len() > max_attrs {
            return Err(Error::TooManyAttrs(attrs.len(), max_attrs));
        }
        rest = rest.get(close + 1..).unwrap_or("").trim_start();
    }
    Ok(attrs)
}

#[cfg(test)]
#[path = "xml_tests.rs"]
mod tests;
