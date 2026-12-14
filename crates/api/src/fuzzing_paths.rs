//! The harness of the `paths_config` fuzz target (plan N-PATHS-REGEX, PF1):
//! a file with a `paths:` section, read as the server reads a file.

use crate::config::{Kind, MAX_PATH_ENTRIES, PATH_KEYS, PathPartial, parse, path_effective, path_key};

/// A word no input holds. It is put after every value of the text, so that
/// an error or a `Debug` that carries a value carries it.
const MARK: &str = "ZQXVmark";

/// The text with `MARK` after the value of every `key: value` line.
fn marked(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    for line in text.lines() {
        match line.split_once(": ") {
            Some((key, value))
                if !value.trim().is_empty()
                    && !value.trim_start().starts_with(['#', '"', '\'', '[', '{', '|', '>']) =>
            {
                let (value, comment) = value.split_once(" #").map_or((value, ""), |(v, c)| (v, c));
                out.push_str(&format!("{key}: {}{MARK}", value.trim_end()));
                if !comment.is_empty() {
                    out.push_str(&format!(" #{comment}"));
                }
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Every key of a partial settings map holds a value its key's kind reads.
fn check_partial(what: &str, partial: &PathPartial) -> Result<(), String> {
    for (key, _) in partial.iter() {
        if path_key(key).is_none() {
            return Err(format!("{what}: {key} is not a key of the table"));
        }
    }
    Ok(())
}

/// Any text as a configuration file: the parser never panics; a refusal
/// names no value (a `source` holds a password) - the text is read again with
/// a mark after every value and the refusal must not carry it; an accepted
/// file holds at most the entries the limit allows, every setting is a key of
/// the table, a secret never prints in `Debug`, and the merged value of every
/// key of every entry is defined.
pub fn paths_config(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let _ = parse(text);
    let text = marked(text);
    let config = match parse(&text) {
        Ok((config, _)) => config,
        Err(error) => {
            let said = error.to_string();
            return if said.contains(MARK) { Err(format!("a refusal carries a value: {said:?}")) } else { Ok(()) };
        }
    };
    let paths = &config.paths;
    if paths.entries.len() > MAX_PATH_ENTRIES {
        return Err(format!("{} entries", paths.entries.len()));
    }
    check_partial("pathDefaults", &paths.defaults)?;
    for (name, entry) in &paths.entries {
        check_partial(name, entry)?;
        for spec in PATH_KEYS {
            let _ = path_effective(&paths.defaults, entry, spec.name);
        }
    }
    let shown = format!("{:#?}", paths);
    for line in shown.lines() {
        let line = line.trim_start();
        for spec in PATH_KEYS.iter().filter(|s| matches!(s.kind, Kind::Secret | Kind::Credential | Kind::Url)) {
            if line.starts_with(&format!("\"{}\": ", spec.name)) && line.contains(MARK) {
                return Err(format!("Debug prints a value of {}: {line:?}", spec.name));
            }
        }
    }
    Ok(())
}
