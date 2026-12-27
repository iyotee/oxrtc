//! The harness of the `config_env` fuzz target (F22KY3): any list of
//! `OXRTC_*` variables through the environment overrides.

use serde_norway::Value;

use crate::config::overrides::{PREFIX, apply};
use crate::config::{Layer, keys, load_layers_tree_with};

/// Most variables taken from the input.
const MAX_VARS: usize = 64;

/// A value this long that appears in a message was echoed.
const ECHO_BYTES: usize = 16;

/// The records of the input are separated by NUL; each is a name, `=`, a
/// value. The name is given the prefix, so that the input reaches the keys.
fn variables(data: &[u8]) -> Vec<(String, String)> {
    data.split(|b| *b == 0)
        .take(MAX_VARS)
        .filter_map(|record| std::str::from_utf8(record).ok())
        .map(|record| {
            let (name, value) = record.split_once('=').unwrap_or((record, ""));
            (format!("{PREFIX}{name}"), value.to_owned())
        })
        .collect()
}

/// Whether `message` repeats a value (a message names the variable, never its
/// value; a short value may be a word the message holds anyway).
fn echoes(message: &str, vars: &[(String, String)]) -> Option<String> {
    vars.iter()
        .map(|(_, value)| value.trim())
        .find(|value| {
            value.len() >= ECHO_BYTES
                && !value.starts_with("expected")
                && !value.starts_with("at most")
                && message.contains(value)
        })
        .map(str::to_owned)
}

/// The input is a list of variables: applying them never panics and does not
/// depend on their order; only the sections of the registry and `paths` are
/// set, one piece per key at most; an error names a variable of the input and
/// holds no value; loading them over an empty document either fails the same
/// way or holds what the pieces set; and a credential read back is the value
/// given.
pub fn config_env(data: &[u8]) -> Result<(), String> {
    let vars = variables(data);
    let mut reversed = vars.clone();
    reversed.reverse();
    let first = apply(&vars);
    let second = apply(&reversed);
    let applied = match (first, second) {
        (Ok(a), Ok(b)) => {
            if a.pieces != b.pieces || a.warnings != b.warnings || a.secrets != b.secrets {
                return Err("the result depends on the order of the variables".to_owned());
            }
            a
        }
        (Err(a), Err(b)) if a.to_string() == b.to_string() => {
            let message = a.to_string();
            if let Some(value) = echoes(&message, &vars) {
                return Err(format!("the error repeats a value: {message} ({value})"));
            }
            return Ok(());
        }
        (a, b) => return Err(format!("the order decides whether it fails: {:?} / {:?}", a.is_ok(), b.is_ok())),
    };
    if applied.pieces.len() > vars.len() {
        return Err("more pieces than variables".to_owned());
    }
    let sections: Vec<&str> = keys::all().map(keys::Key::section).chain(["paths", "pathDefaults"]).collect();
    for piece in &applied.pieces {
        let Value::Mapping(top) = &piece.tree else { return Err("a piece is not a map".to_owned()) };
        let known = top.len() == 1 && top.keys().all(|k| k.as_str().is_some_and(|k| sections.contains(&k)));
        if !known || !vars.iter().any(|(name, _)| *name == piece.name) {
            return Err(format!("a piece outside the registry: {piece:?}"));
        }
    }
    for warning in &applied.warnings {
        if let Some(value) = echoes(warning, &vars) {
            return Err(format!("a warning repeats a value: {warning} ({value})"));
        }
    }
    for (name, value) in &vars {
        let text = value.trim();
        let credential = ["OXRTC_API_TOKEN", "OXRTC_API_PASSWORD"].contains(&name.to_ascii_uppercase().as_str());
        if credential
            && !text.is_empty()
            && vars.iter().filter(|(other, _)| other.eq_ignore_ascii_case(name)).count() == 1
        {
            let path = name.to_ascii_lowercase().replacen("oxrtc_api_", "api.", 1);
            let read = applied.pieces.iter().find_map(|piece| {
                let mut node = &piece.tree;
                for key in path.split('.') {
                    node = node.get(key)?;
                }
                node.as_str().map(str::to_owned)
            });
            if read.as_deref() != Some(text) {
                return Err(format!("{name} was not read back as written"));
            }
        }
    }
    match load_layers_tree_with(&[Layer::Inline("{}".to_owned())], &vars) {
        Ok(loaded) => {
            let set = crate::config::key_paths::leaves(&loaded.tree);
            for piece in &applied.pieces {
                for path in crate::config::key_paths::leaves(&piece.tree).keys() {
                    if !set.contains_key(path) {
                        return Err(format!("{path} is set by a variable and not in the configuration"));
                    }
                }
            }
        }
        Err(error) => {
            let message = error.to_string();
            if let Some(value) = echoes(&message, &vars) {
                return Err(format!("the load's error repeats a value: {message} ({value})"));
            }
        }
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

    /// Names near the real ones, values of every look.
    fn record() -> impl Strategy<Value = String> {
        let name = prop_oneof![
            Just("API_LISTEN".to_owned()),
            Just("API_TOKEN".to_owned()),
            Just("API_PASSWORD".to_owned()),
            Just("API_MAX_CONNECTIONS_PER_IP".to_owned()),
            Just("WEBRTC_CANDIDATES".to_owned()),
            Just("WEBRTC_ICE_SERVERS_0_URLS".to_owned()),
            Just("WEBRTC_ICE_SERVERS_1_CREDENTIAL".to_owned()),
            Just("STREAMS_CAM".to_owned()),
            Just("STREAMS_CAM_0".to_owned()),
            Just("STREAMS_CAM_1".to_owned()),
            Just("LOG_LEVEL".to_owned()),
            Just("LOG_RTSP".to_owned()),
            Just("FFMPEG_BIN".to_owned()),
            Just("FFMPEG_MJPEG".to_owned()),
            Just("PATHS_CAM_SOURCE".to_owned()),
            Just("PATHDEFAULTS_SOURCEONDEMAND".to_owned()),
            Just("APP_STRICT".to_owned()),
            Just("NOSUCHKEY".to_owned()),
            "[A-Z_0-9]{0,20}"
        ];
        let value = prop_oneof![
            "[ -~]{0,24}",
            Just("yes".to_owned()),
            Just("1,2,3".to_owned()),
            Just("[a, b]".to_owned()),
            Just("rtsp://u:pw@10.0.0.1/x".to_owned()),
            Just("a-long-enough-secret-value".to_owned())
        ];
        (name, value).prop_map(|(name, value)| format!("{name}={value}"))
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn config_env_random_bytes(data in prop::collection::vec(any::<u8>(), 0..300)) {
            prop_assert_eq!(config_env(&data), Ok(()));
        }

        #[test]
        fn config_env_as_written(records in prop::collection::vec(record(), 0..10)) {
            prop_assert_eq!(config_env(records.join("\0").as_bytes()), Ok(()));
        }

        #[test]
        fn config_env_any_text(text in "[ -~\n]{0,200}") {
            prop_assert_eq!(config_env(text.as_bytes()), Ok(()));
        }
    }

    /// The committed seeds of the `config_env` fuzz target pass.
    #[test]
    fn config_env_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/config_env");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(config_env(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 8, "only {replayed} seeds under {}", seeds.display());
    }
}
