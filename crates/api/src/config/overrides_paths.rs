//! `OXRTC_PATHS_<NAME>_<KEY>` and `OXRTC_PATHDEFAULTS_<KEY>` (F22KY3): the keys
//! of a path, MediaMTX's `MTX_PATHS_CAM2_SOURCE`.
//!
//! The registry has one row for `paths.<name>`; the keys of a path are the
//! table of [`super::paths_keys`], so the name is matched against that table.
//! A key is written as MediaMTX writes it (`SOURCEONDEMAND`, the lowercase
//! name of its field) or in snake case (`SOURCE_ON_DEMAND`); the longest key
//! that ends the name wins, so `OXRTC_PATHS_CAM_SOURCE_ON_DEMAND` is the path
//! `cam`, not `cam_source`. A path whose name is a regular expression
//! (`~^cam`) cannot be spelled in a variable's name and is given with `-c`.

use serde_norway::{Number, Value};

use super::overrides_value::{MAX_LIST_ITEMS, boolean};
use super::paths_keys::{self, KeySpec, Kind};

/// What a variable of a path sets.
pub(super) struct PathTarget {
    /// `paths.<name>.<key>` or `pathDefaults.<key>`, one segment each.
    pub path: Vec<String>,
    /// The key's spec.
    pub spec: &'static KeySpec,
}

/// The key and the path a name stands for, if it is one: `rest` is the
/// variable's name without the prefix, in capitals.
pub(super) fn resolve(rest: &str) -> Option<PathTarget> {
    if let Some(keys) = rest.strip_prefix("PATHDEFAULTS_") {
        let (spec, form) = best(keys)?;
        return (form.len() == keys.len())
            .then(|| PathTarget { path: vec!["pathDefaults".to_owned(), spec.name.to_owned()], spec });
    }
    let keys = rest.strip_prefix("PATHS_")?;
    let (spec, form) = best(keys)?;
    let name = keys.get(..keys.len().checked_sub(form.len() + 1)?)?;
    let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then(|| PathTarget { path: vec!["paths".to_owned(), name.to_ascii_lowercase(), spec.name.to_owned()], spec })
}

/// The key whose written form ends `text` (the longest), with that form.
fn best(text: &str) -> Option<(&'static KeySpec, String)> {
    paths_keys::KEYS
        .iter()
        .flat_map(|spec| forms(spec.name).into_iter().map(move |form| (spec, form)))
        .filter(|(_, form)| text == form || text.ends_with(&format!("_{form}")))
        .max_by_key(|(_, form)| form.len())
}

/// MediaMTX's written form of a key and its snake case twin, in capitals.
fn forms(name: &str) -> Vec<String> {
    let flat = name.to_ascii_uppercase();
    let mut snake = String::with_capacity(name.len() + 4);
    let mut before_lower = false;
    for c in name.chars() {
        if c.is_ascii_uppercase() && before_lower {
            snake.push('_');
        }
        before_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        snake.push(c.to_ascii_uppercase());
    }
    if snake == flat { vec![flat] } else { vec![flat, snake] }
}

/// The value of a key of `kind` written as `text`.
pub(super) fn convert(kind: Kind, text: &str) -> Result<Value, String> {
    let text = text.trim();
    match kind {
        Kind::Forward | Kind::Tracks => {
            return Err("is a list of maps: give it in a file or with -c as YAML".to_owned());
        }
        Kind::Networks | Kind::Uints | Kind::Floats => return list(kind, text),
        Kind::Strings => {
            let one: Vec<&str> = text.split(',').map(str::trim).filter(|item| !item.is_empty()).collect();
            return Ok(match one.as_slice() {
                [only] if !text.contains(',') => Value::String((*only).to_owned()),
                _ => Value::Sequence(one.into_iter().map(Value::from).collect()),
            });
        }
        _ => {}
    }
    if text.is_empty() {
        return Ok(Value::Null);
    }
    item(kind, text)
}

/// One scalar.
fn item(kind: Kind, text: &str) -> Result<Value, String> {
    match kind {
        Kind::Bool => boolean(text).map(Value::Bool),
        Kind::Int => text
            .parse::<i64>()
            .map(|n| Value::Number(Number::from(n)))
            .map_err(|_| "expected a whole number".to_owned()),
        Kind::Uint | Kind::Uints => text
            .parse::<u64>()
            .map(|n| Value::Number(Number::from(n)))
            .map_err(|_| "expected a whole number of at least 0".to_owned()),
        Kind::Float | Kind::Floats => match text.parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(Value::Number(Number::from(n))),
            _ => Err("expected a number".to_owned()),
        },
        Kind::Enum(names) => names
            .iter()
            .find(|name| name.eq_ignore_ascii_case(text))
            .map(|name| Value::String((*name).to_owned()))
            .ok_or_else(|| format!("expected one of {}", names.join(", "))),
        _ => Ok(Value::String(text.to_owned())),
    }
}

/// A comma separated list; an empty text is an empty list.
fn list(kind: Kind, text: &str) -> Result<Value, String> {
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim).filter(|part| !part.is_empty()) {
        if out.len() == MAX_LIST_ITEMS {
            return Err(format!("at most {MAX_LIST_ITEMS} items"));
        }
        out.push(item(kind, part)?);
    }
    Ok(Value::Sequence(out))
}

/// Whether the key's value is a credential, registered as a secret.
pub(super) fn is_secret(kind: Kind) -> bool {
    matches!(kind, Kind::Secret | Kind::Credential)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(rest: &str) -> Option<(Vec<String>, &'static str)> {
        resolve(rest).map(|t| (t.path, t.spec.name))
    }

    #[test]
    fn a_path_key_is_written_flat_or_in_snake_case() {
        let want = Some((vec!["paths".into(), "cam2".into(), "sourceOnDemand".into()], "sourceOnDemand"));
        assert_eq!(target("PATHS_CAM2_SOURCEONDEMAND"), want);
        assert_eq!(target("PATHS_CAM2_SOURCE_ON_DEMAND"), want);
    }

    #[test]
    fn the_longest_key_that_ends_the_name_wins() {
        let got = target("PATHS_CAM_SOURCE_ON_DEMAND").map(|(path, _)| path);
        assert_eq!(got, Some(vec!["paths".into(), "cam".into(), "sourceOnDemand".into()]));
        let got = target("PATHS_FRONT_DOOR_SOURCE").map(|(path, _)| path);
        assert_eq!(got, Some(vec!["paths".into(), "front_door".into(), "source".into()]));
    }

    #[test]
    fn the_defaults_take_a_key_and_no_name() {
        let got = target("PATHDEFAULTS_SOURCEONDEMAND");
        assert_eq!(got, Some((vec!["pathDefaults".into(), "sourceOnDemand".into()], "sourceOnDemand")));
        assert_eq!(target("PATHDEFAULTS_CAM_SOURCE"), None);
    }

    #[test]
    fn a_name_that_is_no_path_variable_is_not_one() {
        assert_eq!(target("PATHS_SOURCE"), None);
        assert_eq!(target("PATHS_CAM_NOSUCHKEY"), None);
        assert_eq!(target("API_LISTEN"), None);
    }

    #[test]
    fn values_follow_the_keys_kind() {
        assert_eq!(convert(Kind::Bool, "yes"), Ok(Value::Bool(true)));
        assert_eq!(convert(Kind::Uint, "5"), Ok(Value::Number(5.into())));
        assert_eq!(convert(Kind::Int, "-1"), Ok(Value::Number((-1).into())));
        assert!(convert(Kind::Uint, "-1").is_err());
        assert_eq!(convert(Kind::Text, "rtsp://h/x,y"), Ok(Value::String("rtsp://h/x,y".into())));
        assert_eq!(convert(Kind::Uints, "1, 2"), Ok(Value::Sequence(vec![1.into(), 2.into()])));
        assert_eq!(convert(Kind::Networks, ""), Ok(Value::Sequence(vec![])));
        assert_eq!(convert(Kind::Strings, "a"), Ok(Value::String("a".into())));
        assert_eq!(convert(Kind::Strings, "a,b"), Ok(Value::Sequence(vec!["a".into(), "b".into()])));
        assert!(convert(Kind::Forward, "x").is_err());
    }
}
