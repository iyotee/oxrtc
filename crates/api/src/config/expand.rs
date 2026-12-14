//! `${NAME}` and `${NAME:default}` in the text of a configuration FILE
//! (F22LD2, D132).
//!
//! The grammar is go2rtc's (`pkg/creds`, read and measured on 1.9.15): an
//! expression is `${` up to the first `}` with no `{` or newline inside; the
//! first `:` at position 1 or later splits the name from the default, which
//! runs to the `}` and may hold `:` and `-` (`${A:-b}` is the default `-b`).
//! The order of lookup is go2rtc's code too: the `env:` section of the files
//! read so far (this one included), then the file `NAME` of
//! `$CREDENTIALS_DIRECTORY` (systemd's `LoadCredential=`), then the process
//! environment. An unset name with no default stays as written.
//!
//! What differs is on purpose, and each point is in D132:
//! - the value is put in where the YAML needs it ([`super::expand_yaml`]):
//!   a value cannot add a key, end a flow collection or start a comment;
//! - a name is 1 to 128 of `A-Za-z0-9_.-`, never `.` or `..`: go2rtc joins
//!   `../../x` into the credentials path;
//! - a credential is a regular file of at most 64 KiB inside the directory
//!   (a symlink may point only to a file that stays in it, as Kubernetes
//!   mounts do);
//! - an unset name with no default is said (name and line, never a value),
//!   and is an error when [`Context::strict`] is set;
//! - the values are registered as secrets ([`oxrtc_core::secret_values`]);
//! - nothing is expanded twice, at most [`MAX_EXPRESSIONS`] expressions and
//!   [`MAX_EXPANDED_BYTES`] come out.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use oxrtc_core::secret_values::{self, Registered};
use serde_norway::Value;

use super::ConfigError;

/// Most expressions one file may hold.
pub const MAX_EXPRESSIONS: usize = 4096;
/// Most bytes the expanded text may have.
pub const MAX_EXPANDED_BYTES: usize = 16 * 1024 * 1024;
/// Largest credential file.
pub const MAX_CREDENTIAL_BYTES: u64 = 64 * 1024;
/// Longest name.
pub const MAX_NAME: usize = 128;
/// Most entries one `env:` section may hold.
pub const MAX_ENV_ENTRIES: usize = 256;
/// The variable that names the credentials directory (systemd sets it).
pub const CREDENTIALS_VARIABLE: &str = "CREDENTIALS_DIRECTORY";

/// One `${...}` found in a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expression<'a> {
    /// Offset of the `$`.
    pub start: usize,
    /// Offset after the `}`.
    pub end: usize,
    /// What is looked up.
    pub name: &'a str,
    /// What stands in when nothing is found.
    pub default: Option<&'a str>,
}

/// The expression that begins exactly at `at`, if one does.
pub fn expression_at(text: &str, at: usize) -> Option<Expression<'_>> {
    let rest = text.get(at..)?.strip_prefix("${")?;
    let close = rest.find(['}', '{', '\n'])?;
    if !rest.get(close..)?.starts_with('}') || close == 0 {
        return None;
    }
    let inner = rest.get(..close)?;
    let (name, default) = match inner.find(':') {
        Some(colon) if colon > 0 => (inner.get(..colon)?, inner.get(colon + 1..)),
        _ => (inner, None),
    };
    Some(Expression { start: at, end: at + 2 + close + 1, name, default })
}

/// Whether `name` may be looked up: it becomes a file name.
pub fn valid_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && name != "."
        && name != ".."
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

type ProcessLookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// What a lookup knows: the `env:` sections read so far, the credentials
/// directory and the process environment.
pub struct Context {
    env: BTreeMap<String, String>,
    credentials: Option<PathBuf>,
    process: ProcessLookup,
    /// An unset name with no default is an error, not a warning
    /// (`app.strict`, `--strict`).
    pub strict: bool,
    /// Whether the values found become secrets. A check of a text that
    /// nobody loads (`POST /api/config?check`) must not fill the registry.
    register_values: bool,
}

impl Context {
    /// The real process: its environment and its `$CREDENTIALS_DIRECTORY`.
    pub fn from_process() -> Self {
        let credentials = std::env::var_os(CREDENTIALS_VARIABLE).filter(|v| !v.is_empty()).map(PathBuf::from);
        Self::new(credentials, Box::new(|name| std::env::var(name).ok()))
    }

    /// A context over the given credentials directory and environment lookup
    /// (the tests give theirs, and never touch the process's).
    pub fn new(credentials: Option<PathBuf>, process: ProcessLookup) -> Self {
        Self { env: BTreeMap::new(), credentials, process, strict: false, register_values: true }
    }

    /// This context for a check: what it finds is not registered as a secret.
    #[must_use]
    pub fn checking(mut self) -> Self {
        self.register_values = false;
        self
    }

    /// Reads the `env:` section of a file's raw text, before the text is
    /// expanded: a later file sees an earlier one's, and so does this one.
    /// A text that does not parse has none (go2rtc: the same). Every value is
    /// registered as a secret. Returns what was refused, in words.
    pub fn learn_env(&mut self, raw: &str) -> Vec<String> {
        let mut said = Vec::new();
        if !raw.contains("env") {
            return said;
        }
        let Ok(Value::Mapping(root)) = serde_norway::from_str::<Value>(raw) else { return said };
        let Some(Value::Mapping(section)) = root.get("env") else { return said };
        for (key, value) in section.iter().take(MAX_ENV_ENTRIES) {
            let Some(name) = key.as_str().filter(|name| valid_name(name)) else {
                said.push("env: a name is 1 to 128 of A-Za-z0-9_.- and not . or .., one is skipped".to_owned());
                continue;
            };
            let text = match value {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => {
                    said.push(format!("env: {name} is not a text, skipped"));
                    continue;
                }
            };
            if self.register_values {
                said.extend(register(&text));
            }
            self.env.insert(name.to_owned(), text);
        }
        if section.len() > MAX_ENV_ENTRIES {
            said.push(format!("env: at most {MAX_ENV_ENTRIES} names are read, the rest are skipped"));
        }
        said
    }

    /// The value of `name`, in go2rtc's order. Words about what was refused
    /// (a credential that is too large, that leaves its directory) go to
    /// `said`.
    pub fn lookup(&self, name: &str, said: &mut Vec<String>) -> Option<String> {
        if let Some(value) = self.env.get(name) {
            return Some(value.clone());
        }
        if let Some(dir) = &self.credentials {
            match read_credential(dir, name) {
                Ok(Some(value)) => return Some(value),
                Ok(None) => {}
                Err(why) => said.push(format!("credential {name}: {why}")),
            }
        }
        (self.process)(name)
    }
}

/// Registers `value` as a secret and says when that did not work.
pub(super) fn register(value: &str) -> Option<String> {
    match secret_values::register(value) {
        Registered::Full => Some(format!(
            "{} secret values are kept already: a further value is not hidden from the log",
            secret_values::MAX_VALUES
        )),
        Registered::TooLong => Some(format!(
            "a value of more than {} bytes is not hidden from the log (it is no credential)",
            secret_values::MAX_LEN
        )),
        Registered::Added | Registered::Known | Registered::TooShort => None,
    }
}

/// The credential `name` of `dir`: `Ok(None)` when there is none.
fn read_credential(dir: &Path, name: &str) -> Result<Option<String>, &'static str> {
    let path = dir.join(name);
    let Ok(real) = path.canonicalize() else { return Ok(None) };
    let inside = dir.canonicalize().is_ok_and(|home| real.starts_with(home));
    if !inside {
        return Err("a link that leaves the credentials directory is not followed");
    }
    let file = std::fs::File::open(&real).map_err(|_| "cannot be read")?;
    let meta = file.metadata().map_err(|_| "cannot be read")?;
    if !meta.is_file() {
        return Err("is not a regular file");
    }
    if meta.len() > MAX_CREDENTIAL_BYTES {
        return Err("is larger than 64 KiB");
    }
    let mut bytes = Vec::new();
    file.take(MAX_CREDENTIAL_BYTES).read_to_end(&mut bytes).map_err(|_| "cannot be read")?;
    let text = String::from_utf8(bytes).map_err(|_| "is not UTF-8 text")?;
    Ok(Some(text.trim().to_owned()))
}

/// What [`expand`] made of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expanded {
    /// The text with its expressions replaced.
    pub text: String,
    /// What the operator should know: an unset name, a refused credential.
    /// Never a value.
    pub warnings: Vec<String>,
}

/// The text of a FILE with its expressions replaced as `ctx` says.
pub fn expand(text: &str, ctx: &Context) -> Result<Expanded, ConfigError> {
    if !text.contains("${") {
        return Ok(Expanded { text: text.to_owned(), warnings: Vec::new() });
    }
    let mut warnings = Vec::new();
    let mut resolve = |name: &str, default: Option<&str>, line: usize| -> Result<Option<String>, ConfigError> {
        if !valid_name(name) {
            warnings.push(format!("${{{}}} is not a name that can be looked up, line {line}", shown(name)));
            return Ok(None);
        }
        let mut said = Vec::new();
        let found = ctx.lookup(name, &mut said);
        warnings.extend(said.into_iter().map(|s| format!("{s}, line {line}")));
        if let Some(value) = found {
            if ctx.register_values {
                warnings.extend(register(&value));
            }
            return Ok(Some(value));
        }
        if let Some(default) = default {
            return Ok(Some(default.to_owned()));
        }
        if ctx.strict {
            return Err(ConfigError::Invalid(format!("${{{name}}} is not set and has no default, line {line}")));
        }
        warnings.push(format!("${{{name}}} is not set and has no default, line {line}"));
        Ok(None)
    };
    let text = super::expand_yaml::run(text, &mut resolve)?;
    Ok(Expanded { text, warnings })
}

/// A name cut for a message: it is the operator's text, not a value, but it
/// may be anything.
fn shown(name: &str) -> String {
    name.chars().take(40).filter(|c| !c.is_control()).collect()
}

#[cfg(test)]
#[path = "expand_tests.rs"]
mod tests;
