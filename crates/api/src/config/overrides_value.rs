//! How the text of an `OXRTC_*` variable becomes the value of its key
//! (F22KY3): by the key's [`Kind`] in the registry, never by guessing.
//!
//! The booleans are MediaMTX's `yes` and `no` besides `true` and `false`
//! (`on`, `off`, `1` and `0` too); a list is comma separated, and an empty
//! value is an empty list (MediaMTX's rule); an empty value of any other kind
//! leaves the key at its default. Every message says what was expected and
//! never what was given: a value may be a password.

use serde_norway::{Number, Value};

use super::keys::{Kind, Unit};

/// The most items a comma separated list holds.
pub(super) const MAX_LIST_ITEMS: usize = 256;

/// The value of a key of `kind` written as `text`; `Err` is the sentence that
/// follows the variable's name.
pub(super) fn convert(kind: &Kind, text: &str) -> Result<Value, String> {
    match kind {
        Kind::List(inner) | Kind::OneOrMany(inner) => list(inner, text),
        Kind::Any => any(text),
        other => scalar(other, text),
    }
}

/// A single value of the kinds a list item may have too: an empty text is
/// `Null` (the key's default).
fn scalar(kind: &Kind, text: &str) -> Result<Value, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Value::Null);
    }
    match kind {
        Kind::Bool => boolean(text).map(Value::Bool),
        Kind::Int { min, max, unit } => whole(text, *min, *max, *unit),
        Kind::Enum(names) => names
            .iter()
            .find(|name| name.eq_ignore_ascii_case(text))
            .map(|name| Value::String((*name).to_owned()))
            .ok_or_else(|| format!("expected one of {}", names.join(", "))),
        Kind::Memory => Ok(match text.parse::<u64>() {
            Ok(n) => Value::Number(Number::from(n)),
            Err(_) => Value::String(text.to_owned()),
        }),
        Kind::Ports if text.starts_with('[') => sequence(text, PORTS),
        Kind::Ports if text.contains(',') => ports(text),
        Kind::Origins => Ok(origins(text)),
        _ => Ok(Value::String(text.to_owned())),
    }
}

/// What a pair of ports is expected to be.
const PORTS: &str = "two ports from 1 to 65535";

/// `40000,41000`: two ports, as a list (the form a list of numbers takes elsewhere).
fn ports(text: &str) -> Result<Value, String> {
    let numbers: Option<Vec<u64>> = items(text).map(|item| item.parse::<u64>().ok()).collect();
    match numbers.as_deref() {
        Some([first, last]) => {
            Ok(Value::Sequence(vec![Value::Number(Number::from(*first)), Value::Number(Number::from(*last))]))
        }
        _ => Err(format!("expected {PORTS}")),
    }
}

/// `true`, `false`, `yes`, `no`, `on`, `off`, `1` or `0`, in any case.
pub(super) fn boolean(text: &str) -> Result<bool, String> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => Err("expected yes, no, true or false".to_owned()),
    }
}

/// A whole number from `min` to `max`.
fn whole(text: &str, min: u64, max: Option<u64>, unit: Unit) -> Result<Value, String> {
    let bound = match max {
        Some(max) => format!("from {min} to {max}"),
        None if min > 0 => format!("of at least {min}"),
        None => String::new(),
    };
    let words = match unit {
        Unit::Millis => " of milliseconds",
        Unit::Seconds => " of seconds",
        Unit::Mib => " of MiB",
        Unit::Kib => " of KiB",
        Unit::Count => "",
    };
    let expected = || format!("expected a whole number{words} {bound}").trim_end().to_owned();
    let n = text.parse::<u64>().map_err(|_| expected())?;
    if n < min || max.is_some_and(|max| n > max) {
        return Err(expected());
    }
    Ok(Value::Number(Number::from(n)))
}

/// `*`, or origins separated by commas.
fn origins(text: &str) -> Value {
    if text == "*" {
        return Value::String("*".to_owned());
    }
    let items: Vec<Value> = items(text).map(Value::from).collect();
    match items.as_slice() {
        [one] => one.clone(),
        _ => Value::Sequence(items),
    }
}

/// The non-empty items of a comma separated text, trimmed.
fn items(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').map(str::trim).filter(|item| !item.is_empty())
}

/// A list: its items by the inner kind; an empty text is an empty list.
fn list(inner: &Kind, text: &str) -> Result<Value, String> {
    let mut out = Vec::new();
    for item in items(text) {
        if out.len() == MAX_LIST_ITEMS {
            return Err(format!("at most {MAX_LIST_ITEMS} items"));
        }
        out.push(scalar(inner, item)?);
    }
    Ok(Value::Sequence(out))
}

/// A value of several shapes: written as a YAML list or map between brackets
/// when it starts with `[` or `{`, else the text itself (`*`, a slate text).
fn any(text: &str) -> Result<Value, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Value::Null);
    }
    if text.starts_with(['[', '{']) {
        return sequence(text, "a list or a map written between brackets");
    }
    Ok(Value::String(text.to_owned()))
}

/// A YAML flow list or map; the error never repeats it.
fn sequence(text: &str, expected: &str) -> Result<Value, String> {
    serde_norway::from_str::<Value>(text)
        .ok()
        .filter(|value| matches!(value, Value::Sequence(_) | Value::Mapping(_)))
        .ok_or_else(|| format!("expected {expected}"))
}

/// A source text as it is: a stream's source holds commas (an FFmpeg
/// argument list) and colons, so nothing splits or reads it.
pub(super) fn source(text: &str) -> Result<Value, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("expected a source".to_owned());
    }
    Ok(Value::String(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(min: u64, max: Option<u64>) -> Kind {
        Kind::Int { min, max, unit: Unit::Count }
    }

    #[test]
    fn booleans_take_mediamtxs_words_in_any_case() {
        for yes in ["yes", "YES", "true", "True", "on", "1"] {
            assert_eq!(convert(&Kind::Bool, yes), Ok(Value::Bool(true)), "{yes}");
        }
        for no in ["no", "No", "false", "off", "0"] {
            assert_eq!(convert(&Kind::Bool, no), Ok(Value::Bool(false)), "{no}");
        }
        assert_eq!(convert(&Kind::Bool, "maybe"), Err("expected yes, no, true or false".to_owned()));
        assert_eq!(convert(&Kind::Bool, ""), Ok(Value::Null));
    }

    #[test]
    fn a_count_is_a_whole_number_in_its_bounds_and_the_message_says_which() {
        assert_eq!(convert(&int(1, None), " 8 "), Ok(Value::Number(8.into())));
        let at_least = Err("expected a whole number of at least 1".to_owned());
        assert_eq!(convert(&int(1, None), "0"), at_least);
        assert_eq!(convert(&int(1, None), "-3"), at_least);
        assert_eq!(convert(&int(1, None), "1.5"), at_least);
        assert_eq!(convert(&int(1, Some(9)), "10"), Err("expected a whole number from 1 to 9".to_owned()));
        let millis = Kind::Int { min: 0, max: Some(60), unit: Unit::Millis };
        assert_eq!(convert(&millis, "x"), Err("expected a whole number of milliseconds from 0 to 60".to_owned()));
        assert_eq!(convert(&int(0, None), "x"), Err("expected a whole number".to_owned()));
    }

    #[test]
    fn a_word_is_matched_without_regard_to_case_and_comes_back_canonical() {
        let kind = Kind::Enum(&["go2rtc", "oxrtc"]);
        assert_eq!(convert(&kind, "OxRTC"), Ok(Value::String("oxrtc".into())));
        assert_eq!(convert(&kind, "other"), Err("expected one of go2rtc, oxrtc".to_owned()));
    }

    #[test]
    fn a_list_is_comma_separated_and_an_empty_value_is_an_empty_list() {
        let kind = Kind::List(&Kind::Text);
        let two = Value::Sequence(vec!["192.168.1.20".into(), "203.0.113.5:8555".into()]);
        assert_eq!(convert(&kind, "192.168.1.20, 203.0.113.5:8555,"), Ok(two));
        assert_eq!(convert(&kind, ""), Ok(Value::Sequence(vec![])));
        let words = Kind::List(&Kind::Enum(&["udp4", "tcp4"]));
        assert_eq!(convert(&words, "UDP4,tcp4"), Ok(Value::Sequence(vec!["udp4".into(), "tcp4".into()])));
        assert!(convert(&words, "udp4,sctp").is_err());
    }

    #[test]
    fn origins_are_a_star_a_name_or_a_list() {
        assert_eq!(convert(&Kind::Origins, "*"), Ok(Value::String("*".into())));
        assert_eq!(convert(&Kind::Origins, "https://a.example"), Ok(Value::String("https://a.example".into())));
        let two = Value::Sequence(vec!["https://a.example".into(), "https://b.example".into()]);
        assert_eq!(convert(&Kind::Origins, "https://a.example,https://b.example"), Ok(two));
    }

    #[test]
    fn a_pair_of_ports_is_a_range_a_list_or_two_numbers_between_commas() {
        let pair = Value::Sequence(vec![40000.into(), 41000.into()]);
        assert_eq!(convert(&Kind::Ports, "40000, 41000"), Ok(pair.clone()));
        assert_eq!(convert(&Kind::Ports, "[40000, 41000]"), Ok(pair));
        assert_eq!(convert(&Kind::Ports, "40000-41000"), Ok(Value::String("40000-41000".into())));
        assert_eq!(convert(&Kind::Ports, "40000,41000,42000"), Err("expected two ports from 1 to 65535".to_owned()));
        assert_eq!(convert(&Kind::Ports, "40000,x"), Err("expected two ports from 1 to 65535".to_owned()));
    }

    #[test]
    fn a_memory_size_is_a_number_or_its_text() {
        assert_eq!(convert(&Kind::Memory, "256"), Ok(Value::Number(256.into())));
        assert_eq!(convert(&Kind::Memory, "12.5%"), Ok(Value::String("12.5%".into())));
    }

    #[test]
    fn any_is_text_unless_it_is_written_between_brackets() {
        assert_eq!(convert(&Kind::Any, "*"), Ok(Value::String("*".into())));
        assert_eq!(convert(&Kind::Any, "[garden, porch]"), Ok(Value::Sequence(vec!["garden".into(), "porch".into()])));
        assert_eq!(convert(&Kind::Any, "[garden"), Err("expected a list or a map written between brackets".to_owned()));
    }

    #[test]
    fn a_message_never_holds_the_value() {
        let secret = "hunter2-correct-horse";
        for kind in [Kind::Bool, int(1, Some(5)), Kind::Enum(&["a", "b"]), Kind::Any] {
            if let Err(message) = convert(&kind, &format!("[{secret}")) {
                assert!(!message.contains(secret), "{message}");
            }
        }
    }
}
