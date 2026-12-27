//! Several configurations in one (go2rtc's `-c` given more than once, D63).
//!
//! go2rtc reads each `-c` in turn into the same structure: a file, a text
//! that starts with `{` (YAML or JSON), or `key.sub=value`, which it writes
//! out as `{key: {sub: value}}`. Here the pieces are merged as `PATCH
//! /api/config` merges (maps key by key, anything else replaced by the later
//! one) and the result is read as one document, so a key of the later piece
//! wins whatever section it is in. Everything is bounded: a piece is a file
//! of at most [`MAX_CONFIG_BYTES`] bytes or an argument, and there are at
//! most [`MAX_LAYERS`] of them.

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_norway::{Mapping, Value};

use super::overrides;
use super::print::{Effective, refuse_masks};
use super::provenance::Provenance;
use super::{Config, ConfigError, ExpandContext, MAX_CONFIG_BYTES, expand, parse};

/// Most pieces one configuration is made of.
pub const MAX_LAYERS: usize = 16;

/// Longest dotted path of a `key.sub=value` piece.
pub const MAX_SET_DEPTH: usize = 8;

/// One piece of the configuration.
#[derive(Clone, PartialEq, Eq)]
pub enum Layer {
    /// A file.
    File(PathBuf),
    /// YAML or JSON given as it is.
    Inline(String),
    /// `key.sub=value`: the value alone is set at the path.
    Set {
        /// The keys from the section down.
        path: Vec<String>,
        /// The value, read as a YAML scalar (or list) when it is one.
        value: String,
    },
}

impl fmt::Debug for Layer {
    /// An inline text and a value may hold a password: only their shape shows.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => f.debug_tuple("File").field(path).finish(),
            Self::Inline(text) => write!(f, "Inline({} bytes)", text.len()),
            Self::Set { path, .. } => write!(f, "Set({})", path.join(".")),
        }
    }
}

impl Layer {
    /// What a `-c` argument is, as go2rtc reads it: a text starting with
    /// `{` is a document, `a.b=value` sets one key, anything else is a file.
    /// A `:` or a path separator before the `=` makes it a file (a path such
    /// as `C:/lab.d/go2rtc=1.yaml`). A segment in double quotes may itself
    /// hold a dot (`streams."cam.1"=rtsp://h/x` sets `streams.cam.1`, a
    /// stream named with a dot, which a bare `.` could not spell).
    pub fn of_argument(arg: &str) -> Result<Self, ConfigError> {
        if arg.starts_with('{') {
            return Ok(Self::Inline(arg.to_owned()));
        }
        if let Some((keys, value)) = arg.split_once('=') {
            let is_path = keys.contains(['/', '\\', ':']);
            if !is_path && keys.contains('.') {
                let bad_set =
                    || ConfigError::Invalid(format!("-c: a key.sub=value has 2 to {MAX_SET_DEPTH} keys, none empty"));
                let path = split_dotted(keys).ok_or_else(bad_set)?;
                let bad = path.len() < 2 || path.iter().any(|key| key.is_empty() || key.contains(char::is_whitespace));
                if bad || path.len() > MAX_SET_DEPTH {
                    return Err(bad_set());
                }
                if value.len() > MAX_CONFIG_BYTES {
                    return Err(ConfigError::TooLarge { limit: MAX_CONFIG_BYTES });
                }
                return Ok(Self::Set { path, value: value.to_owned() });
            }
        }
        Ok(Self::File(PathBuf::from(arg)))
    }

    /// The piece as a YAML tree, and what loading it warned of.
    fn tree(&self, ctx: &mut ExpandContext) -> Result<(Value, Vec<String>), ConfigError> {
        match self {
            Self::File(path) => {
                let (text, said) = read_expanded(path, ctx)?;
                Ok((tree_of(&text)?, said))
            }
            Self::Inline(text) => Ok((tree_of(text)?, Vec::new())),
            Self::Set { path, value } => {
                let leaf = serde_norway::from_str::<Value>(value)
                    .ok()
                    .filter(|v| matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Sequence(_)))
                    .unwrap_or_else(|| Value::String(value.clone()));
                let tree = path.iter().rev().fold(leaf, |inner, key| {
                    let mut map = Mapping::new();
                    map.insert(Value::from(key.as_str()), inner);
                    Value::Mapping(map)
                });
                Ok((tree, Vec::new()))
            }
        }
    }
}

/// Splits a `-c` left part on `.`, except inside a pair of double quotes,
/// so that `streams."cam.1"` is the two segments `streams` and `cam.1`.
/// `None` for an unterminated quote or a quote not preceded by the start of
/// the string or a `.` (`a"b".c` is not a grammar this grants).
fn split_dotted(keys: &str) -> Option<Vec<String>> {
    let mut segments = Vec::new();
    let mut rest = keys;
    loop {
        if let Some(after_quote) = rest.strip_prefix('"') {
            let end = after_quote.find('"')?;
            segments.push(after_quote[..end].to_owned());
            rest = &after_quote[end + 1..];
        } else if let Some(i) = rest.find('.') {
            let segment = &rest[..i];
            if segment.contains('"') {
                return None;
            }
            segments.push(segment.to_owned());
            rest = &rest[i + 1..];
            continue;
        } else {
            if rest.contains('"') {
                return None;
            }
            segments.push(rest.to_owned());
            return Some(segments);
        }
        if rest.is_empty() {
            return Some(segments);
        }
        rest = rest.strip_prefix('.')?;
    }
}

fn tree_of(text: &str) -> Result<Value, ConfigError> {
    if text.len() > MAX_CONFIG_BYTES {
        return Err(ConfigError::TooLarge { limit: MAX_CONFIG_BYTES });
    }
    if text.trim().is_empty() {
        return Ok(Value::Mapping(Mapping::new()));
    }
    match serde_norway::from_str(text).map_err(|e| ConfigError::Yaml(e.to_string()))? {
        Value::Null => Ok(Value::Mapping(Mapping::new())),
        map @ Value::Mapping(_) => Ok(map),
        _ => Err(ConfigError::Invalid("the document: expected a map".into())),
    }
}

/// A file's text, at most [`MAX_CONFIG_BYTES`] bytes of it.
pub(super) fn read_text(path: &Path) -> Result<String, ConfigError> {
    let io = |source| ConfigError::Io { path: path.to_owned(), source };
    let file = std::fs::File::open(path).map_err(io)?;
    let mut text = String::new();
    let cap = u64::try_from(MAX_CONFIG_BYTES).unwrap_or(u64::MAX).saturating_add(1);
    file.take(cap).read_to_string(&mut text).map_err(io)?;
    Ok(text)
}

/// A file as it is loaded (F22LD2): its `env:` section learned, then its
/// `${NAME}` expressions replaced, as `ctx` says. What it warned of comes with
/// the text, never a value.
pub(super) fn read_expanded(path: &Path, ctx: &mut ExpandContext) -> Result<(String, Vec<String>), ConfigError> {
    let raw = read_text(path)?;
    let mut warnings = ctx.learn_env(&raw);
    let done = expand(&raw, ctx)?;
    warnings.extend(done.warnings);
    Ok((done.text, warnings))
}

impl Layer {
    /// What names the piece in a message: the path of a file, `inline` for a
    /// document, the dotted key of a `key.sub=value` (never its value, which
    /// may be a password).
    pub fn describe(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Inline(_) => "inline".to_owned(),
            Self::Set { path, .. } => path.join("."),
        }
    }
}

/// `error` of the piece `number` (counted from 1), as one that names it: a
/// file that exists and does not parse says which of the `-c` it is.
fn of_source(number: usize, layer: &Layer, error: ConfigError) -> ConfigError {
    let place = format!("source {number} ({})", layer.describe());
    match error {
        ConfigError::Yaml(text) => ConfigError::Yaml(format!("{place}: {text}")),
        ConfigError::Invalid(text) => ConfigError::Invalid(format!("{place}: {text}")),
        other => other,
    }
}

/// The configuration the pieces make together, the warnings logged. One file
/// is read as it is. A file that does not exist is a warning and is skipped
/// (go2rtc skips it too: a container starts with its configuration given by
/// `-c key=value` and no file) unless nothing else was read, in which case
/// the missing file is the error: a start from no configuration at all would
/// only complain of a credential, and the path is what the operator needs.
pub fn load_layers(layers: &[Layer]) -> Result<Config, ConfigError> {
    let loaded = load_layers_tree(layers)?;
    for warning in loaded.warnings {
        tracing::warn!("config: {warning}");
    }
    Ok(loaded.config)
}

/// What the pieces make together, read once: the typed configuration, the
/// merged tree it was read from (what a reload compares by key path,
/// `F22RL1`) and the warnings the parser gave - not logged, the caller says
/// them where it reports.
#[derive(Debug, Clone)]
pub struct LoadedTree {
    /// The configuration, as the parser read it.
    pub config: Config,
    /// The merged document.
    pub tree: Value,
    /// Unknown keys and the like, as [`parse`] words them.
    pub warnings: Vec<String>,
    /// The source of every leaf of [`LoadedTree::tree`] (F22LD3).
    pub provenance: Provenance,
    /// What each source is called, the first is number 1 (a file's path,
    /// `inline`, the dotted key of a `key.sub=value`).
    pub sources: Vec<String>,
}

impl LoadedTree {
    /// The configuration as it runs, secrets hidden, with where each leaf came
    /// from (`--print-config`, `GET /api/config?effective`).
    pub fn effective(&self) -> Effective {
        Effective::new(&self.tree, &self.provenance, self.sources.clone())
    }

    /// The warnings that `app.strict` turns into an error (and the streams a
    /// start would skip, said at the end of every load).
    pub fn strict_warnings(&self) -> Vec<&str> {
        self.warnings.iter().map(String::as_str).filter(|w| is_strict_warning(w)).collect()
    }

    /// What every load checks at its end: no `***` where a credential belongs,
    /// and, under `app.strict`, no warning that names an unknown key or a
    /// variable that is not set.
    fn finished(mut self) -> Result<Self, ConfigError> {
        refuse_masks(&self.tree)?;
        self.warnings.extend(super::check::refused_streams(&self.config));
        let strict = self.strict_warnings();
        if self.config.app.strict_mode() && !strict.is_empty() {
            let shown: Vec<&str> = strict.iter().copied().take(5).collect();
            let more = strict.len().saturating_sub(shown.len());
            let tail = if more > 0 { format!(" (and {more} more)") } else { String::new() };
            return Err(ConfigError::Invalid(format!("app.strict is on: {}{tail}", shown.join("; "))));
        }
        Ok(self)
    }
}

/// Whether a warning names an unknown key or a variable that is not set: the
/// ones `app.strict` and `--strict` refuse (MediaMTX refuses an unknown key
/// always; go2rtc ignores it, so this is opt-in).
pub fn is_strict_warning(warning: &str) -> bool {
    warning.contains("unknown key ")
        || warning.contains("is not set and has no default")
        || warning.contains("is not a name that can be looked up")
        || warning.contains(super::check::REFUSED)
}

/// [`load_layers`], without logging, and with the merged tree. One file is
/// read as it is (its errors name its own lines). The environment
/// (`OXRTC_<SECTION>_<KEY>`, F22KY3) is the last piece: it beats every other.
pub fn load_layers_tree(layers: &[Layer]) -> Result<LoadedTree, ConfigError> {
    load_layers_tree_with(layers, &overrides::from_process()?)
}

/// [`load_layers_tree`] with the environment given: the `OXRTC_*` variables
/// as (name, value) pairs.
pub fn load_layers_tree_with(layers: &[Layer], env: &[(String, String)]) -> Result<LoadedTree, ConfigError> {
    let applied = overrides::apply(env)?;
    let mut ctx = ExpandContext::from_process();
    if let ([Layer::File(path)], true) = (layers, applied.pieces.is_empty()) {
        let (text, mut warnings) = read_expanded(path, &mut ctx)?;
        let tree = tree_of(&text)?;
        let (config, said) = parse(&text)?;
        warnings.extend(said);
        warnings.extend(applied.warnings);
        register_secrets(&config, &tree, &mut warnings);
        let provenance = Provenance::of(&tree, 1);
        let sources = vec![path.display().to_string()];
        return LoadedTree { config, tree, warnings, provenance, sources }.finished();
    }
    if layers.len() > MAX_LAYERS {
        return Err(ConfigError::Invalid(format!("at most {MAX_LAYERS} configurations (-c) are read")));
    }
    let mut tree = Value::Mapping(Mapping::new());
    let mut missing: Option<ConfigError> = None;
    let mut read_any = !applied.pieces.is_empty();
    let mut said = Vec::new();
    let mut provenance = Provenance::default();
    for (index, layer) in layers.iter().enumerate() {
        match layer.tree(&mut ctx) {
            Ok((piece, warned)) => {
                provenance.merge(&piece, index + 1);
                crate::config_file::merge(&mut tree, piece);
                said.extend(warned.into_iter().map(|w| format!("source {} ({}): {w}", index + 1, layer.describe())));
                read_any = true;
            }
            Err(ConfigError::Io { path, source }) if source.kind() == std::io::ErrorKind::NotFound => {
                tracing::warn!("config: source {} ({}) does not exist, skipped", index + 1, path.display());
                missing.get_or_insert(ConfigError::Io { path, source });
            }
            Err(error) => return Err(of_source(index + 1, layer, error)),
        }
    }
    if let (false, Some(error)) = (read_any, missing) {
        return Err(error);
    }
    let mut sources: Vec<String> = layers.iter().map(Layer::describe).collect();
    for piece in applied.pieces {
        sources.push(format!("env {}", piece.name));
        provenance.merge(&piece.tree, sources.len());
        crate::config_file::merge(&mut tree, piece.tree);
    }
    let text = serde_norway::to_string(&tree).map_err(|e| ConfigError::Yaml(e.to_string()))?;
    let (config, warnings) = parse(&text)?;
    said.extend(warnings);
    said.extend(applied.warnings);
    said.extend(applied.secrets.iter().filter_map(|value| super::expand::register(value)));
    register_secrets(&config, &tree, &mut said);
    LoadedTree { config, tree, warnings: said, provenance, sources }.finished()
}

/// The credentials a configuration holds are secrets wherever they turn up in
/// a message, not only as a URL's user information (`oxrtc_core::secret_values`).
fn register_secrets(config: &Config, tree: &Value, warnings: &mut Vec<String>) {
    let values = [&config.api.password, &config.api.token, &config.rtsp.password]
        .into_iter()
        .flatten()
        .chain(config.webrtc.ice_servers.iter().flat_map(|ice| [&ice.username, &ice.credential]).flatten());
    warnings.extend(values.filter_map(|value| super::expand::register(value)));
    warnings.extend(super::secrets::values(tree).iter().filter_map(|value| super::expand::register(value)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(arg: &str) -> Layer {
        Layer::of_argument(arg).unwrap_or(Layer::Inline(String::new()))
    }

    #[test]
    fn go2rtcs_three_kinds_of_argument() {
        assert_eq!(of("go2rtc.yaml"), Layer::File("go2rtc.yaml".into()));
        assert_eq!(of("{log: {level: debug}}"), Layer::Inline("{log: {level: debug}}".into()));
        assert_eq!(
            of("log.level=trace"),
            Layer::Set { path: vec!["log".into(), "level".into()], value: "trace".into() }
        );
        // Paths with an equals sign are files, as are names with no dot before it.
        assert_eq!(of("C:/lab.d/go2rtc=1.yaml"), Layer::File("C:/lab.d/go2rtc=1.yaml".into()));
        assert_eq!(of("a=b"), Layer::File("a=b".into()));
    }

    #[test]
    fn a_set_with_an_empty_key_or_too_deep_is_refused() {
        assert!(Layer::of_argument("log..level=1").is_err());
        assert!(Layer::of_argument(".level=1").is_err());
        let deep = format!("{}=1", ["k"; MAX_SET_DEPTH].join("."));
        assert!(Layer::of_argument(&deep).is_ok());
        let deeper = format!("{}=1", ["k"; MAX_SET_DEPTH + 1].join("."));
        assert!(Layer::of_argument(&deeper).is_err());
    }

    #[test]
    fn a_quoted_segment_may_hold_a_dot() {
        // A stream named "cam.1" cannot be reached by a bare `.` path (it
        // would read as the two keys `cam` and `1`); quoting it keeps the
        // dot inside one segment.
        assert_eq!(
            of(r#"streams."cam.1"=rtsp://h/x"#),
            Layer::Set { path: vec!["streams".into(), "cam.1".into()], value: "rtsp://h/x".into() }
        );
        assert_eq!(of(r#""a.b"."c.d"=v"#), Layer::Set { path: vec!["a.b".into(), "c.d".into()], value: "v".into() });
    }

    #[test]
    fn a_malformed_quote_is_refused_not_misread() {
        // An unterminated quote, and a quote that does not open at the
        // start of a segment, are refused rather than read literally.
        assert!(Layer::of_argument(r#"streams."cam=x"#).is_err());
        assert!(Layer::of_argument(r#"a"b".c=x"#).is_err());
        // A lone quoted segment has no dot of its own: still too shallow.
        assert!(Layer::of_argument(r#""cam.1"=x"#).is_err());
    }

    #[test]
    fn later_pieces_win_and_maps_merge() {
        let layers = [
            Layer::Inline("api: {listen: '127.0.0.1:0', allow_unauthenticated: true}\nlog: {level: warn}\n".into()),
            Layer::Inline("{\"log\": {\"level\": \"debug\"}, \"streams\": {\"a\": [\"rtsp://x/y\"]}}".into()),
            of("rtsp.max_connections_per_ip=7"),
            of("api.allow_unauthenticated=false"),
            of("api.token=abc"),
        ];
        let config = load_layers(&layers).unwrap_or_default();
        assert_eq!(config.log.level, "debug");
        assert_eq!(config.rtsp.max_connections_per_ip, Some(7));
        assert!(!config.api.allow_unauthenticated);
        assert_eq!(config.api.token.as_deref(), Some("abc"));
        assert_eq!(config.api.listen, "127.0.0.1:0");
        assert_eq!(config.streams, vec![("a".to_owned(), vec!["rtsp://x/y".to_owned()])]);
    }

    #[test]
    fn a_value_is_read_as_yaml_so_a_number_is_a_number() {
        let layers = [of("api.max_streams=12"), of("api.allow_unauthenticated=true")];
        let config = load_layers(&layers).unwrap();
        assert_eq!(config.api.streams.max_streams, Some(12));
    }

    #[test]
    fn the_number_of_pieces_is_bounded() {
        let many: Vec<Layer> = (0..=MAX_LAYERS).map(|_| Layer::Inline("{}".into())).collect();
        assert!(load_layers(&many).is_err());
        assert!(load_layers(&many[..MAX_LAYERS]).is_ok());
    }

    #[test]
    fn a_piece_that_is_not_a_map_is_refused_without_its_text() {
        let error = load_layers(&[Layer::Inline("{a: 1}".into()), Layer::Inline("[secret-token]".into())]);
        let shown = error.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(!shown.contains("secret-token"), "{shown}");
        assert!(shown.contains("map"), "{shown}");
    }

    #[test]
    fn the_debug_form_hides_what_may_be_a_secret() {
        let shown = format!("{:?}", [Layer::Inline("{api: {password: hunter2}}".into()), of("api.token=hunter2")]);
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    #[test]
    fn a_missing_file_is_skipped_when_something_else_was_read() {
        // go2rtc skips a file that does not exist: a container started with
        // its configuration on the command line has none.
        let layers = [Layer::File("definitely/not/here.yaml".into()), of("api.allow_unauthenticated=true")];
        let config = load_layers(&layers).unwrap();
        assert!(config.api.allow_unauthenticated);
    }

    #[test]
    fn nothing_read_at_all_is_an_error_naming_the_path() {
        for layers in [
            vec![Layer::File("definitely/not/here.yaml".into())],
            vec![Layer::File("definitely/not/here.yaml".into()), Layer::File("nor/here.yaml".into())],
        ] {
            let shown = load_layers(&layers).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(shown.contains("definitely") && shown.contains("here.yaml"), "{shown}");
        }
    }

    #[test]
    fn a_piece_that_does_not_parse_names_its_number_and_never_its_value() {
        let layers = [of("api.allow_unauthenticated=true"), Layer::Inline("{a: [secret-token".into())];
        let shown = load_layers(&layers).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(shown.contains("source 2 (inline)"), "{shown}");
        let layers = [Layer::Inline("{}".into()), Layer::Inline("[1]".into())];
        let shown = load_layers(&layers).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(shown.contains("source 2 (inline)") && shown.contains("map"), "{shown}");
    }
}

#[cfg(test)]
#[path = "strict_tests.rs"]
mod strict_tests;
