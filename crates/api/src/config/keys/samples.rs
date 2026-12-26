//! The values a key is tried with: the ones the parser must accept and the
//! ones it must refuse (`apps/oxrtc/tests/registry.rs`).

use serde_norway::{Mapping, Number, Value};

use super::{Key, Kind};

fn text(s: &str) -> Value {
    Value::String(s.to_owned())
}

fn number(n: u64) -> Value {
    Value::Number(Number::from(n))
}

/// What a `<name>` segment stands for in a sample: a name every map takes,
/// or the module / vendor the section knows.
fn placeholder(path: &str, segment: &str) -> String {
    match (path.split('.').next(), segment) {
        (Some("log"), _) => "webrtc".to_owned(),
        (Some("vendors"), _) => "ring".to_owned(),
        (_, "<NAME>") => "DEMO".to_owned(),
        _ => "demo".to_owned(),
    }
}

/// Sets `path` to `value` in `tree`, creating the maps (and the one-element
/// lists a `[]` stands for) on the way.
fn set(tree: &mut Mapping, path: &str, whole: &str, value: Value) {
    let (head, rest) = match path.split_once('.') {
        Some((head, rest)) => (head, Some(rest)),
        None => (path, None),
    };
    let list = head.ends_with("[]");
    let name = head.trim_end_matches("[]");
    let name = if name.starts_with('<') { placeholder(whole, name) } else { name.to_owned() };
    let slot = tree.entry(text(&name)).or_insert(Value::Null);
    match (rest, list) {
        (None, false) => *slot = value,
        (None, true) => *slot = Value::Sequence(vec![value]),
        (Some(rest), false) => {
            if !slot.is_mapping() {
                *slot = Value::Mapping(Mapping::new());
            }
            if let Some(inner) = slot.as_mapping_mut() {
                set(inner, rest, whole, value);
            }
        }
        (Some(rest), true) => {
            if !slot.is_sequence() {
                *slot = Value::Sequence(vec![Value::Mapping(Mapping::new())]);
            }
            if let Some(Value::Mapping(inner)) = slot.as_sequence_mut().and_then(|items| items.first_mut()) {
                set(inner, rest, whole, value);
            }
        }
    }
}

/// A document holding `key` set to `value` and the companions it needs.
pub(super) fn document(key: &Key, value: Value) -> Value {
    let mut tree = Mapping::new();
    for (path, companion) in key.with {
        // A companion that is a whole number is one (a deadline held against another).
        set(&mut tree, path, path, companion.parse::<u64>().map_or_else(|_| text(companion), number));
    }
    set(&mut tree, key.path, key.path, value);
    Value::Mapping(tree)
}

fn seq(items: Vec<Value>) -> Value {
    Value::Sequence(items)
}

pub(super) fn valid(kind: &Kind) -> Vec<Value> {
    match kind {
        Kind::Bool => vec![Value::Bool(true), Value::Bool(false)],
        Kind::Text => vec![text("sample")],
        Kind::Int { min, max, .. } => {
            let high = max.unwrap_or(min + 1000);
            let mut out = vec![number(*min), number(min + (high - min) / 2), number(high)];
            out.dedup();
            out
        }
        Kind::Address => vec![text("127.0.0.1:9000"), text(":9000")],
        Kind::Url => vec![text("http://host.example.net:8123"), text("https://host.example.net")],
        Kind::Ip => vec![text("127.0.0.1"), text("::1")],
        Kind::Network => vec![text("192.168.1.5"), text("10.0.0.0/8"), text("fd00::/8")],
        Kind::Color => vec![text("#202020"), text("#E0E0E0")],
        Kind::Any => vec![text("sample")],
        Kind::Path => vec![text("/some/path")],
        Kind::Pem => vec![text("some/file.pem")],
        Kind::Enum(words) => words.iter().map(|w| text(w)).collect(),
        Kind::List(inner) => inner.valid().into_iter().take(2).map(|v| seq(vec![v])).collect(),
        Kind::OneOrMany(inner) => {
            let one = inner.valid();
            let mut out: Vec<Value> = one.iter().take(1).cloned().collect();
            out.push(seq(one.into_iter().take(2).collect()));
            out
        }
        Kind::Ports => vec![seq(vec![number(40000), number(41000)]), text("40000-41000")],
        Kind::Memory => vec![text("10%"), number(256), text("256MiB"), text("2GiB")],
        Kind::Origins => vec![
            text("*"),
            text("http://app.example.net"),
            seq(vec![text("http://a.example.net"), text("https://b.example.net:8443")]),
        ],
        Kind::Records => {
            let mut server = Mapping::new();
            server.insert(text("urls"), seq(vec![text("stun:stun.example.net:3478")]));
            vec![seq(vec![Value::Mapping(server)])]
        }
        Kind::Section => Vec::new(),
        Kind::Sampled { valid, .. } => valid.iter().map(|w| text(w)).collect(),
    }
}

pub(super) fn refused(kind: &Kind) -> Vec<Value> {
    match kind {
        Kind::Bool => vec![text("zq9x"), seq(vec![Value::Bool(true)])],
        Kind::Int { min, max, .. } => {
            let mut out = vec![text("zq9x"), seq(vec![number(1)])];
            if *min > 0 {
                out.push(number(min - 1));
            }
            if let Some(max) = max {
                out.push(number(max + 1));
            }
            out
        }
        Kind::Enum(words) => {
            let mut out = vec![seq(vec![text("zq9x")])];
            if !words.contains(&"zq9x") {
                out.push(text("zq9x"));
            }
            out
        }
        Kind::Url => vec![text("zq9x"), text("ftp://host.example.net")],
        Kind::Ip => vec![text("zq9x"), text("127.0.0.1:80")],
        Kind::Network => vec![text("zq9x"), text("10.0.0.0/99")],
        Kind::Color => vec![text("zq9x"), text("#12345"), text("202020"), seq(vec![text("#202020")])],
        Kind::Text | Kind::Address | Kind::Path | Kind::Pem => vec![seq(vec![text("zq9x")])],
        Kind::List(_) => vec![seq(vec![seq(vec![text("zq9x")])])],
        Kind::Ports => vec![text("zq9x"), seq(vec![number(1)]), seq(vec![number(50000), number(40000)])],
        Kind::Memory => vec![text("zq9x"), text("0%"), text("101%")],
        Kind::Sampled { refused, .. } => refused.iter().map(|w| text(w)).collect(),
        Kind::OneOrMany(_) | Kind::Origins | Kind::Records | Kind::Section | Kind::Any => Vec::new(),
    }
}
