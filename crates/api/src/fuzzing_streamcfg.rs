//! The harness of the `stream_config` fuzz target (F21G3, D189): the body of
//! `PUT` and `PATCH /api/v1/config/streams/{name}`.

use serde_json::Value;

use crate::config_v1::merge;
use crate::config_v1::model::{MAX_BODY, StreamConfig, Tagger};
use crate::config_v1::options::OPTIONS;

/// A stream as it runs when the patch arrives.
fn base() -> StreamConfig {
    StreamConfig {
        sources: vec!["rtsp://user:planted-password-1@camera/x".to_owned()],
        options: [("preload".to_owned(), Value::String("video&audio".to_owned()))].into(),
    }
}

/// Every string a value holds that is not an object's key.
fn strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) if text.len() >= 6 => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
        Value::Object(map) => map.values().for_each(|item| strings(item, out)),
        _ => {}
    }
}

/// Every key of every object a value holds.
fn keys(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| keys(item, out)),
        Value::Object(map) => {
            for (key, item) in map {
                out.push(key.clone());
                keys(item, out);
            }
        }
        _ => {}
    }
}

/// Any bytes as a body, as a `PUT` reads it and as a `PATCH` merges it into a
/// stream that has a password: no panic; a body past the bounds of
/// `merge::measure` is refused before the merge; the merged object is read
/// with `StreamConfig::from_json` or refused with a message that names a key
/// and quotes no string value of the body; what is read has only the keys of
/// the object (`name`, `sources`, the registered options); its view hides
/// the password; the same object has the same tag and another one has
/// another; the merge never grows past the body and the base together.
pub fn stream_config(data: &[u8]) -> Result<(), String> {
    let Ok(body) = serde_json::from_slice::<Value>(data.get(..data.len().min(MAX_BODY)).unwrap_or_default()) else {
        return Ok(());
    };
    let (mut values, mut names) = (Vec::new(), Vec::new());
    strings(&body, &mut values);
    keys(&body, &mut names);
    let refuses_text = |message: &str| -> Result<(), String> {
        for value in &values {
            if message.contains(value.as_str()) && !names.iter().any(|name| name.contains(value.as_str())) {
                return Err(format!("a message quotes a value of the body: {message:?}"));
            }
        }
        Ok(())
    };
    // As a PUT.
    match StreamConfig::from_json("cam", &body) {
        Ok(config) => accepted(&config)?,
        Err(invalid) => refuses_text(&invalid.0)?,
    }
    // As a PATCH.
    if let Err(refusal) = merge::measure(&body) {
        return refuses_text(&refusal.to_string());
    }
    let current = base();
    let mut merged = current.secret_json("cam");
    merge::apply(&mut merged, &body);
    if merged.to_string().len() > current.secret_json("cam").to_string().len() + data.len() * 2 + 64 {
        return Err("the merge grew past the body and the base".to_owned());
    }
    match StreamConfig::from_json("cam", &merged) {
        Ok(config) => accepted(&config),
        Err(invalid) => {
            // The base's own password is in the merged object: it is no value
            // of the body, and a message must not quote it either.
            if invalid.0.contains("planted-password-1") {
                return Err(format!("a message quotes the stored password: {:?}", invalid.0));
            }
            refuses_text(&invalid.0)
        }
    }
}

/// What a configuration read from a body must hold.
fn accepted(config: &StreamConfig) -> Result<(), String> {
    if let Some(key) = config.options.keys().find(|key| !OPTIONS.iter().any(|option| option.name() == key.as_str())) {
        return Err(format!("an option that is not registered was read: {key:?}"));
    }
    let view = config.view("cam");
    let Value::Object(map): &Value = &view else { return Err("a view is not an object".to_owned()) };
    let allowed = |key: &String| key == "name" || key == "sources" || config.options.contains_key(key);
    if let Some(key) = map.keys().find(|key| !allowed(key)) {
        return Err(format!("a view has the key {key:?}"));
    }
    let shown = view.to_string();
    for source in &config.sources {
        if let Ok(spec) = oxrtc_core::SourceSpec::parse(source)
            && spec.redacted() != spec.expose()
            && shown.contains(spec.expose())
        {
            return Err("a view shows a source with its credentials".to_owned());
        }
    }
    let tagger = Tagger::default();
    let tag = tagger.etag("cam", config);
    if tag != tagger.etag("cam", &config.clone()) {
        return Err("the same object has two tags".to_owned());
    }
    let mut other = config.clone();
    other.sources.push("fake:other".to_owned());
    if tag == tagger.etag("cam", &other) {
        return Err("two objects share a tag".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use proptest::prelude::*;

    use super::stream_config;

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(512)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// Any bytes as a body.
        #[test]
        fn stream_config_random_bytes(data in prop::collection::vec(any::<u8>(), 0..400)) {
            prop_assert_eq!(stream_config(&data), Ok(()));
        }

        /// Bodies shaped like the object: sources, an option, a planted
        /// value in a place it does not belong.
        #[test]
        fn stream_config_as_written(
            name in prop::sample::select(vec!["\"cam\"", "\"other\"", "1", "null"]),
            sources in prop::sample::select(vec![
                "[\"rtsp://u:planted-secret-77@h/x\"]",
                "[\"fake:a\", \"fake:b\"]",
                "[]",
                "null",
                "\"planted-secret-77\"",
                "[1]",
            ]),
            extra in prop::sample::select(vec![
                "{\"preload\": \"video\"}",
                "{\"preload\": null}",
                "{\"preload\": \"planted-secret-77=1\"}",
                "{\"planted-secret-77\": 1}",
                "{\"etag\": \"x\"}",
                "{}",
            ]),
        ) {
            let extra: serde_json::Value = serde_json::from_str(extra).unwrap();
            let mut body = serde_json::json!({
                "name": serde_json::from_str::<serde_json::Value>(name).unwrap(),
                "sources": serde_json::from_str::<serde_json::Value>(sources).unwrap(),
            });
            if let (Some(map), Some(more)) = (body.as_object_mut(), extra.as_object()) {
                map.extend(more.clone());
            }
            prop_assert_eq!(stream_config(body.to_string().as_bytes()), Ok(()));
        }
    }

    /// The committed seeds of the `stream_config` fuzz target pass.
    #[test]
    fn stream_config_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/stream_config");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(stream_config(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 4, "only {replayed} seeds under {}", seeds.display());
    }
}
