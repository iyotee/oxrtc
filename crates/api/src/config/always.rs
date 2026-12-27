//! `always_available:` (oxrtc's own, F24P1): which streams show a slate while
//! their source is away, and what the slate is.
//!
//! MediaMTX 1.21.3 has `alwaysAvailable` (a path flag), `alwaysAvailableTracks`,
//! `alwaysAvailableFile` and `alwaysAvailableRecorded`, per path, refused on a
//! path with a regular expression and with `sourceOnDemand`; go2rtc 1.9.15 has
//! nothing (the picture freezes, then the stream ends). This section reads
//! MediaMTX's four keys under their oxrtc names and its track spellings, and
//! lifts what only its design needed: a stream selected by `*` or by a
//! pattern, and an on-demand source, are fine (`hold` is the explicit choice
//! to keep a source connected with no reader).
//!
//! The parser makes [`AlwaysSection`]; [`AlwaysSection::load`] reads the
//! files it names (bounded, before the server starts) and
//! [`LoadedAlways::gap_config`] gives a stream its [`GapConfig`].

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use oxrtc_core::gap::{MAX_FILE_BYTES, MAX_IMAGE_BYTES};
use oxrtc_core::paths::PathPattern;
use oxrtc_core::{Codec, GapConfig, GapFile, GapText, TrackInfo};
use serde_norway::Value;

use super::ConfigError;
use super::always_keys as keys;

/// The most entries `streams` lists.
pub const MAX_ENTRIES: usize = 4096;

/// Every key of `always_available:`, in the order the documents list them.
pub const ALWAYS_KEYS: [&str; 19] = [
    "streams",
    "max_active",
    "after_ms",
    "connect_ms",
    "quiet_ms",
    "min_ms",
    "hold",
    "recorded",
    "tracks",
    "codec",
    "width",
    "height",
    "fps",
    "text",
    "clock",
    "background",
    "foreground",
    "file",
    "image",
];

/// Which streams an entry of `streams` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selector {
    /// `*`: every stream no other entry names.
    All,
    /// A stream by its name.
    Name(String),
    /// `~pattern`: MediaMTX's regular-expression path, read by the same matcher
    /// as the `paths:` table (Go's syntax, bounded).
    Pattern(PathPattern),
}

impl Selector {
    fn parse(text: &str, path: &str) -> Result<Self, ConfigError> {
        if text == "*" {
            return Ok(Self::All);
        }
        if text.starts_with('~') {
            return match PathPattern::parse(text) {
                Ok(pattern) if !text.strip_prefix('~').unwrap_or_default().is_empty() => Ok(Self::Pattern(pattern)),
                Ok(_) => Err(keys::invalid(path, "a stream name, * or a ~pattern that is not empty")),
                Err(error) => Err(ConfigError::Invalid(format!("{path}: expected a ~pattern that compiles ({error})"))),
            };
        }
        if oxrtc_core::hub::validate_name(text).is_err() {
            return Err(keys::invalid(
                path,
                "a stream name (1 to 256 bytes, the rule of every other key), * or a ~pattern",
            ));
        }
        Ok(Self::Name(text.to_owned()))
    }

    /// How a message names the entry (a name, `*` or the pattern's `~`).
    fn shown(&self) -> String {
        match self {
            Self::All => "*".to_owned(),
            Self::Name(name) => name.clone(),
            Self::Pattern(_) => "~".to_owned(),
        }
    }
}

/// The video codec of a slate whose source's codec cannot be made.
pub type CodecChoice = Option<Codec>;

/// The keys of one layer: the section's own, or one entry's override. Each
/// is `None` while the layer does not say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlwaysOptions {
    /// `after_ms`.
    pub after_ms: Option<u64>,
    /// `connect_ms`.
    pub connect_ms: Option<u64>,
    /// `quiet_ms`.
    pub quiet_ms: Option<u64>,
    /// `min_ms`.
    pub min_ms: Option<u64>,
    /// `hold`.
    pub hold: Option<bool>,
    /// `recorded`.
    pub recorded: Option<bool>,
    /// `tracks`: fixes the slate's shape.
    pub tracks: Option<Vec<TrackInfo>>,
    /// `codec`: `Some(None)` is `same`.
    pub codec: Option<CodecChoice>,
    /// `width`.
    pub width: Option<u32>,
    /// `height`.
    pub height: Option<u32>,
    /// `fps`.
    pub fps: Option<u32>,
    /// `text`, by cause.
    pub text: GapText,
    /// `clock`.
    pub clock: Option<bool>,
    /// `background`.
    pub background: Option<[u8; 3]>,
    /// `foreground`.
    pub foreground: Option<[u8; 3]>,
    /// `file`: the operator's segment (config file only; read at load).
    pub file: Option<PathBuf>,
    /// `image`: the operator's still (config file only; read at load).
    pub image: Option<PathBuf>,
}

impl AlwaysOptions {
    /// Reads `<key>` of a layer; whether it is one of the layer's keys.
    fn key(&mut self, key: &str, value: &Value, path: &str, said: &mut Vec<String>) -> Result<bool, ConfigError> {
        match key {
            "after_ms" => self.after_ms = keys::millis(value, path, 0)?,
            "connect_ms" => self.connect_ms = keys::millis(value, path, 0)?,
            "quiet_ms" => self.quiet_ms = keys::millis(value, path, 500)?,
            "min_ms" => self.min_ms = keys::millis(value, path, 0)?,
            "hold" => self.hold = keys::flag(value, path)?,
            "recorded" => self.recorded = keys::flag(value, path)?,
            "tracks" => self.tracks = keys::tracks(value, path)?,
            "codec" => self.codec = keys::codec(value, path)?,
            "width" => self.width = keys::width(value, path)?,
            "height" => self.height = keys::height(value, path)?,
            "fps" => self.fps = keys::fps(value, path)?,
            "text" => self.text = keys::text(value, path, said)?,
            "clock" => self.clock = keys::flag(value, path)?,
            "background" => self.background = keys::colour(value, path)?,
            "foreground" => self.foreground = keys::colour(value, path)?,
            "file" => self.file = keys::file_path(value, path)?,
            "image" => self.image = keys::file_path(value, path)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// `file` is exclusive with `tracks`, `image` with both (MediaMTX's rule).
    fn check(&self, at: &str) -> Result<(), ConfigError> {
        let clash = |a: &str, b: &str| ConfigError::Invalid(format!("{at}{a} and {at}{b} cannot be used together"));
        if self.file.is_some() && self.tracks.is_some() {
            return Err(clash("file", "tracks"));
        }
        if self.image.is_some() && self.tracks.is_some() {
            return Err(clash("image", "tracks"));
        }
        if self.image.is_some() && self.file.is_some() {
            return Err(clash("image", "file"));
        }
        Ok(())
    }

    /// Whether the layer says what the slate is made of.
    fn has_content(&self) -> bool {
        self.tracks.is_some() || self.file.is_some() || self.image.is_some()
    }

    /// This layer over `base`: its own keys win; `tracks`, `file` and `image`
    /// are one unit (a layer that sets any of them replaces all three, so an
    /// entry's `file` is never in conflict with the section's `tracks`).
    fn over(&self, base: &Self) -> Self {
        let content = if self.has_content() { self } else { base };
        let pick = |own: &Option<String>, other: &Option<String>| own.clone().or_else(|| other.clone());
        Self {
            after_ms: self.after_ms.or(base.after_ms),
            connect_ms: self.connect_ms.or(base.connect_ms),
            quiet_ms: self.quiet_ms.or(base.quiet_ms),
            min_ms: self.min_ms.or(base.min_ms),
            hold: self.hold.or(base.hold),
            recorded: self.recorded.or(base.recorded),
            tracks: content.tracks.clone(),
            codec: self.codec.or(base.codec),
            width: self.width.or(base.width),
            height: self.height.or(base.height),
            fps: self.fps.or(base.fps),
            text: GapText {
                connecting: pick(&self.text.connecting, &base.text.connecting),
                away: pick(&self.text.away, &base.text.away),
                refused: pick(&self.text.refused, &base.text.refused),
                failed: pick(&self.text.failed, &base.text.failed),
                forced: pick(&self.text.forced, &base.text.forced),
            },
            clock: self.clock.or(base.clock),
            background: self.background.or(base.background),
            foreground: self.foreground.or(base.foreground),
            file: content.file.clone(),
            image: content.image.clone(),
        }
    }
}

/// One entry of `streams`: who, and what it overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlwaysEntry {
    /// The stream or streams.
    pub selector: Selector,
    /// The keys the entry sets itself (the map form).
    pub options: AlwaysOptions,
}

/// `always_available:`; empty (no entry) is off.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlwaysSection {
    /// `always_available.max_active`: generators at once; `None` is the core's.
    pub max_active: Option<usize>,
    /// The section's own keys: what every listed stream starts from.
    pub defaults: AlwaysOptions,
    /// `always_available.streams`, in file order.
    pub entries: Vec<AlwaysEntry>,
}

impl AlwaysSection {
    /// Whether any stream has a slate.
    pub fn is_on(&self) -> bool {
        !self.entries.is_empty()
    }

    /// The keys a stream lives with, or `None` when it is not listed: its own
    /// entry over the section's keys; failing a name, the `*` entry.
    pub fn options_for(&self, name: &str) -> Option<AlwaysOptions> {
        let named = self.entries.iter().find(|e| matches!(&e.selector, Selector::Name(n) if n == name));
        let matching = || self.entries.iter().find(|e| matches!(&e.selector, Selector::Pattern(p) if p.is_match(name)));
        let entry = named.or_else(matching).or_else(|| self.entries.iter().find(|e| e.selector == Selector::All))?;
        Some(entry.options.over(&self.defaults))
    }

    /// What the API may not change: the paths the server reads at load, by
    /// entry (a `PATCH /api/config` never moves `file` or `image`).
    pub fn read_paths(&self) -> Vec<(String, Option<&Path>, Option<&Path>)> {
        let mut out = vec![(String::new(), self.defaults.file.as_deref(), self.defaults.image.as_deref())];
        out.extend(
            self.entries.iter().map(|e| (e.selector.shown(), e.options.file.as_deref(), e.options.image.as_deref())),
        );
        out.retain(|(_, file, image)| file.is_some() || image.is_some());
        out
    }

    /// Reads every file the section names, each once, bounded (the size is
    /// checked before the bytes are read), and keeps them for
    /// [`LoadedAlways::gap_config`]. An error names the key.
    pub fn load(&self) -> Result<LoadedAlways, ConfigError> {
        let mut files = HashMap::new();
        let mut layers = vec![("always_available".to_owned(), &self.defaults)];
        layers.extend(
            self.entries.iter().map(|e| (format!("always_available.streams.{}", e.selector.shown()), &e.options)),
        );
        for (at, options) in layers {
            for (key, path, limit) in
                [("file", &options.file, MAX_FILE_BYTES), ("image", &options.image, MAX_IMAGE_BYTES)]
            {
                if let Some(path) = path
                    && !files.contains_key(path)
                {
                    files.insert(path.clone(), read_bounded(path, limit, &format!("{at}.{key}"))?);
                }
            }
        }
        Ok(LoadedAlways { section: self.clone(), files })
    }
}

/// The section with the bytes of its files: what the binary hands the hub.
#[derive(Debug, Clone, Default)]
pub struct LoadedAlways {
    section: AlwaysSection,
    files: HashMap<PathBuf, Bytes>,
}

impl LoadedAlways {
    /// The section as parsed.
    pub fn section(&self) -> &AlwaysSection {
        &self.section
    }

    /// The slate of stream `name`, or `None` when it has none.
    pub fn gap_config(&self, name: &str) -> Option<Arc<GapConfig>> {
        let options = self.section.options_for(name)?;
        let default = GapConfig::default();
        let bytes_of = |path: &Option<PathBuf>| path.as_ref().and_then(|p| self.files.get(p).cloned());
        Some(Arc::new(GapConfig {
            after: options.after_ms.map_or(default.after, std::time::Duration::from_millis),
            connect: options.connect_ms.map_or(default.connect, std::time::Duration::from_millis),
            quiet: options.quiet_ms.map(std::time::Duration::from_millis),
            min_slate: options.min_ms.map_or(default.min_slate, std::time::Duration::from_millis),
            hold: options.hold.unwrap_or(default.hold),
            recorded: options.recorded.unwrap_or(default.recorded),
            tracks: options.tracks.clone(),
            codec: options.codec.unwrap_or(None),
            width: options.width.unwrap_or(default.width),
            height: options.height.unwrap_or(default.height),
            fps: options.fps,
            text: options.text.clone(),
            clock: options.clock.unwrap_or(default.clock),
            background: options.background.unwrap_or(default.background),
            foreground: options.foreground.unwrap_or(default.foreground),
            file: bytes_of(&options.file).map(|bytes| GapFile {
                name: options
                    .file
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                bytes,
            }),
            image: bytes_of(&options.image),
            max_active: self.section.max_active.unwrap_or(default.max_active),
        }))
    }
}

/// A file of at most `limit` bytes: its size is read first and the read
/// itself is bounded again, so a file that grows is not read whole. The error
/// names `key`, never the path (the operating system's text carries it).
fn read_bounded(path: &Path, limit: usize, key: &str) -> Result<Bytes, ConfigError> {
    let refused = |why: &str| ConfigError::Invalid(format!("{key}: {why}"));
    // A directory cannot be opened as a file on every system: say what it is.
    if std::fs::metadata(path).is_ok_and(|m| !m.is_file()) {
        return Err(refused("not a file"));
    }
    let file = std::fs::File::open(path).map_err(|e| {
        refused(match e.kind() {
            std::io::ErrorKind::NotFound => "no such file",
            std::io::ErrorKind::PermissionDenied => "not readable",
            _ => "cannot be opened",
        })
    })?;
    let meta = file.metadata().map_err(|_| refused("cannot be read"))?;
    if !meta.is_file() {
        return Err(refused("not a file"));
    }
    let too_big = || refused(&format!("larger than {} MiB", limit / (1024 * 1024)));
    if usize::try_from(meta.len()).map_or(true, |len| len > limit) {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|_| refused("cannot be read"))?;
    if bytes.len() > limit {
        return Err(too_big());
    }
    if bytes.is_empty() {
        return Err(refused("empty"));
    }
    Ok(Bytes::from(bytes))
}

/// `streams`: a name, `*` or a pattern; a list of them; or a map of them to
/// overrides.
fn entries(value: &Value, said: &mut Vec<String>) -> Result<Vec<AlwaysEntry>, ConfigError> {
    const AT: &str = "always_available.streams";
    let mut out: Vec<AlwaysEntry> = Vec::new();
    let mut add = |selector: Selector, options: AlwaysOptions| -> Result<(), ConfigError> {
        if out.len() >= MAX_ENTRIES {
            return Err(keys::invalid(AT, &format!("at most {MAX_ENTRIES} entries")));
        }
        if out.iter().any(|e| e.selector == selector) {
            return Err(ConfigError::Invalid(format!("{AT}: a stream is listed twice")));
        }
        out.push(AlwaysEntry { selector, options });
        Ok(())
    };
    match value {
        Value::Null => {}
        Value::String(text) => add(Selector::parse(text, AT)?, AlwaysOptions::default())?,
        Value::Sequence(items) => {
            for (i, item) in items.iter().enumerate() {
                let path = format!("{AT}[{i}]");
                let text = item.as_str().ok_or_else(|| keys::invalid(&path, "a stream name, * or a ~pattern"))?;
                add(Selector::parse(text, &path)?, AlwaysOptions::default())?;
            }
        }
        Value::Mapping(map) => {
            for (key, value) in map {
                let name = key.as_str().ok_or_else(|| keys::invalid(AT, "stream names as keys"))?;
                let selector = Selector::parse(name, AT)?;
                let path = format!("{AT}.{}", selector.shown());
                let mut options = AlwaysOptions::default();
                match value {
                    Value::Null => {}
                    Value::Mapping(own) => {
                        for (key, value) in own {
                            let Some(key) = key.as_str() else {
                                said.push(format!("non-string key in {path} ignored"));
                                continue;
                            };
                            let at = format!("{path}.{}", key.chars().take(32).collect::<String>());
                            if !options.key(key, value, &at, said)? {
                                if ALWAYS_SECTION_ONLY.contains(&key) {
                                    return Err(keys::invalid(&at, "a key of the section, not of one stream"));
                                }
                                said.push(format!("unknown key {at} ignored"));
                            }
                        }
                    }
                    _ => return Err(keys::invalid(&path, "a map of overrides")),
                }
                options.check(&format!("{path}."))?;
                add(selector, options)?;
            }
        }
        _ => return Err(keys::invalid(AT, "a stream name, a list of them or a map")),
    }
    Ok(out)
}

/// The keys only the section takes.
const ALWAYS_SECTION_ONLY: [&str; 2] = ["streams", "max_active"];

/// `always_available:` of a document.
pub(super) fn parse(value: &Value, said: &mut Vec<String>) -> Result<AlwaysSection, ConfigError> {
    let mut section = AlwaysSection::default();
    let map = match value {
        Value::Null => return Ok(section),
        Value::Mapping(map) => map,
        _ => return Err(keys::invalid("always_available", "a map")),
    };
    for (key, value) in map {
        let Some(key) = key.as_str() else {
            said.push("non-string key in always_available ignored".to_owned());
            continue;
        };
        let path = format!("always_available.{}", key.chars().take(32).collect::<String>());
        match key {
            "streams" => section.entries = entries(value, said)?,
            "max_active" => section.max_active = max_active(value, &path)?,
            _ => {
                if !section.defaults.key(key, value, &path, said)? {
                    said.push(format!("unknown key {path} ignored"));
                }
            }
        }
    }
    section.defaults.check("always_available.")?;
    Ok(section)
}

/// `max_active`: 1 to the contract's ceiling.
fn max_active(value: &Value, path: &str) -> Result<Option<usize>, ConfigError> {
    let ceiling = oxrtc_core::gap::MAX_ACTIVE_CEILING;
    let expected = || keys::invalid(path, &format!("a whole number from 1 to {ceiling}"));
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => match n.as_u64().and_then(|n| usize::try_from(n).ok()) {
            Some(n) if (1..=ceiling).contains(&n) => Ok(Some(n)),
            _ => Err(expected()),
        },
        _ => Err(expected()),
    }
}

#[cfg(test)]
#[path = "always_tests.rs"]
mod tests;
