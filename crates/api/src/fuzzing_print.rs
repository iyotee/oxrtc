//! The harness of the `config_print` fuzz target (F22LD3): any document through
//! the provenance printer.

use serde_norway::{Mapping, Value};

use crate::config::{Effective, Provenance, refuse_masks};

/// Longest document taken, and the most secrets taken from the input.
const MAX_TEXT: usize = 16 * 1024;
const MAX_SECRETS: usize = 6;

/// `path` of `doc` set to `value`, the maps on the way made (or replaced by
/// one when something else stood there).
fn put(doc: &mut Mapping, path: &[&str], value: Value) {
    let Some((first, rest)) = path.split_first() else { return };
    let key = Value::String((*first).to_owned());
    if rest.is_empty() {
        doc.insert(key, value);
        return;
    }
    if !matches!(doc.get(&key), Some(Value::Mapping(_))) {
        doc.insert(key.clone(), Value::Mapping(Mapping::new()));
    }
    if let Some(Value::Mapping(inner)) = doc.get_mut(&key) {
        put(inner, rest, value);
    }
}

fn without_comments(text: &str) -> String {
    text.lines().map(|line| line.split_once("  # ").map_or(line, |(value, _)| value)).collect::<Vec<_>>().join("\n")
}

/// The bytes before the first NUL are a YAML document, each part after one
/// makes a secret that is put where a secret goes (a password, a token, an
/// ICE server's credential, an `env:` value, a stream's user information).
/// The printer never panics and stays bounded; its text is one line per value
/// with no control character; it holds no byte of any secret, in YAML or in
/// JSON; read back and printed again it is the same text; and a source made
/// of it is refused, since the mask is not a credential.
pub fn config_print(data: &[u8]) -> Result<(), String> {
    let mut parts = data.split(|b| *b == 0);
    let Some(Ok(text)) = parts.next().map(std::str::from_utf8) else { return Ok(()) };
    if text.len() > MAX_TEXT {
        return Ok(());
    }
    let Ok(Value::Mapping(mut doc)) = serde_norway::from_str::<Value>(text) else { return Ok(()) };
    let secrets: Vec<String> = parts
        .take(MAX_SECRETS)
        .enumerate()
        .map(|(i, part)| {
            let hex: String = part.iter().take(24).map(|b| format!("{b:02x}")).collect();
            format!("ZZSECRET{i}x{hex}")
        })
        .collect();
    let at = |i: usize| secrets.get(i).cloned().unwrap_or_default();
    let planted = !secrets.is_empty();
    if planted {
        put(&mut doc, &["api", "password"], Value::String(at(0)));
        put(&mut doc, &["api", "token"], Value::String(at(1)));
        put(&mut doc, &["env", "PLANTED"], Value::String(at(2)));
        put(&mut doc, &["streams", "planted"], Value::String(format!("rtsp://u:{}@10.0.0.1/x", at(3))));
        let mut ice = Mapping::new();
        ice.insert("urls".into(), "turn:t.example:3478".into());
        ice.insert("username".into(), Value::String(at(4)));
        ice.insert("credential".into(), Value::String(at(5)));
        put(&mut doc, &["webrtc", "ice_servers"], Value::Sequence(vec![Value::Mapping(ice)]));
    }
    let tree = Value::Mapping(doc);
    let mut provenance = Provenance::of(&tree, 1);
    if let Value::Mapping(top) = &tree
        && let Some((key, value)) = top.iter().next()
    {
        let mut one = Mapping::new();
        one.insert(key.clone(), value.clone());
        provenance.merge(&Value::Mapping(one), 2);
    }
    let sources = vec!["a.yaml".to_owned(), "b\r\n.yaml".to_owned()];
    let effective = Effective::new(&tree, &provenance, sources.clone());
    let yaml = effective.to_yaml();
    let json = effective.to_json().to_string();
    let baseline = Effective::new(&Value::Null, &Provenance::default(), Vec::new()).to_yaml().len();
    let bound = baseline + 64 * (text.len() + 256);
    if yaml.len() > bound {
        return Err(format!("{} bytes of YAML for {} bytes of document", yaml.len(), text.len()));
    }
    if let Some(c) = yaml.chars().find(|c| *c != '\n' && c.is_control()) {
        return Err(format!("the text holds the control character {c:?}"));
    }
    for secret in &secrets {
        if yaml.contains(secret) || json.contains(secret) {
            return Err(format!("{secret} is printed"));
        }
    }
    let parsed: Value = serde_norway::from_str(&yaml).map_err(|e| format!("the text is not YAML: {e}"))?;
    // The values the process holds as secrets hide wherever they stand, a port
    // number or a default among them (the second pass sees the defaults as
    // written, the first as the registry's): the comparison holds in a process
    // that holds none, which the fuzz target is and a test process shared with
    // others is not.
    if oxrtc_core::secret_values::count() == 0 {
        let again = Effective::new(&parsed, &Provenance::of(&parsed, 1), sources).to_yaml();
        if without_comments(&again) != without_comments(&yaml) {
            return Err(format!("read back and printed again it differs:\n{yaml}\n----\n{again}"));
        }
    }
    if planted && refuse_masks(&parsed).is_ok() {
        return Err("a printed secret was accepted as a source".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(256)
    }

    /// A document near the real ones: sections, lists, scalars of every look.
    fn document() -> impl Strategy<Value = String> {
        let scalar = prop_oneof![
            "[a-z0-9]{0,8}",
            Just("true".to_owned()),
            Just("1e3".to_owned()),
            Just("a #b".to_owned()),
            Just("x: y".to_owned()),
            Just("'q'".to_owned()),
            Just("[1, 2]".to_owned()),
            Just("***".to_owned()),
            Just("rtsp://u:p@h/x".to_owned()),
        ];
        let key = prop_oneof![
            Just("api"),
            Just("rtsp"),
            Just("streams"),
            Just("webrtc"),
            Just("log"),
            Just("env"),
            Just("app"),
            Just("x"),
            Just("a.b")
        ];
        let inner =
            prop_oneof![Just("password"), Just("token"), Just("listen"), Just("level"), Just("k"), Just("ice_servers")];
        prop::collection::vec((key, inner, scalar), 0..8).prop_map(|rows| {
            rows.iter().map(|(k, i, v)| format!("{k}:\n  {i}: \"{}\"\n", v.replace('"', "'"))).collect()
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn config_print_random_bytes(data in prop::collection::vec(any::<u8>(), 0..300)) {
            prop_assert_eq!(config_print(&data), Ok(()));
        }

        #[test]
        fn config_print_as_written(text in document(), secrets in prop::collection::vec("[ -~]{0,12}", 0..8)) {
            let mut data = text.into_bytes();
            for secret in secrets {
                data.push(0);
                data.extend_from_slice(secret.as_bytes());
            }
            prop_assert_eq!(config_print(&data), Ok(()));
        }

        #[test]
        fn config_print_any_text(text in "[ -~\n]{0,200}") {
            prop_assert_eq!(config_print(text.as_bytes()), Ok(()));
        }
    }

    /// The committed seeds of the `config_print` fuzz target pass.
    #[test]
    fn config_print_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/config_print");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(config_print(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 10, "only {replayed} seeds under {}", seeds.display());
    }
}
