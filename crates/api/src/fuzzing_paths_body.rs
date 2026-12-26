//! The harness of the `paths_body` fuzz target (N-PATHS-REGEX PA2): the JSON
//! body of `POST`, `PATCH` and `PUT /api/paths/config` and `PATCH
//! /api/paths/defaults`.

use serde_json::Value;

use crate::config::{PathPartial, PathsSection};
use crate::paths_conf_json::{conf_json, read_body};
use crate::paths_store::{Change, apply};

/// The longest value of the body that must not come back in a refusal: a
/// shorter one may be a word the refusal itself uses.
const QUOTED_AT: usize = 12;

fn strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) if s.len() >= QUOTED_AT => out.push(s.clone()),
        Value::Array(items) => items.iter().for_each(|v| strings(v, out)),
        Value::Object(map) => map.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

/// Any bytes as a request body: no panic; a refusal is one short line of
/// printable text that quotes no value of the body (a source holds a
/// password); an accepted body shows as JSON that, sent back, reads as the
/// same settings (a size is shown to one decimal, so the second showing is the
/// first); and the five changes of the table take it or refuse it, never
/// panic, and a table they take is one the file's own rules accept.
pub fn paths_body(data: &[u8]) -> Result<(), String> {
    let empty = PathsSection::default();
    match read_body(data, None) {
        Ok(partial) => {
            let shown = conf_json("x", &empty.defaults, &partial);
            let again = read_body(shown.to_string().as_bytes(), Some(&partial))
                .map_err(|e| format!("what was shown does not read back: {e}"))?;
            let reshown = conf_json("x", &empty.defaults, &again);
            if reshown != shown {
                return Err("the second showing differs from the first".to_owned());
            }
            if shown.to_string().len() > 1 << 20 {
                return Err("a configuration shown in more than 1 MiB".to_owned());
            }
        }
        Err(said) => {
            if said.len() > 700 || said.chars().any(char::is_control) {
                return Err(format!("a refusal that is long or not one line of text: {said:?}"));
            }
            if let Ok(json) = serde_json::from_slice::<Value>(data) {
                let mut values = Vec::new();
                match &json {
                    Value::Object(map) => map.values().for_each(|v| strings(v, &mut values)),
                    other => strings(other, &mut values),
                }
                if let Some(quoted) = values.iter().find(|v| said.contains(v.as_str())) {
                    return Err(format!("a refusal quotes a value of the body: {quoted:?}"));
                }
            }
        }
    }
    let mut table = empty;
    table.entries.push(("seed".to_owned(), PathPartial::default()));
    for change in [
        Change::Add("x", data),
        Change::Patch("seed", data),
        Change::Replace("seed", data),
        Change::PatchDefaults(data),
    ] {
        if let Ok(next) = apply(&table, change) {
            crate::config::check_paths(&next)
                .map_err(|e| format!("a table taken but refused by the file's rules: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use proptest::prelude::*;

    use super::paths_body;

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(512)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// Any bytes as a body.
        #[test]
        fn paths_body_random_bytes(data in prop::collection::vec(any::<u8>(), 0..300)) {
            prop_assert_eq!(paths_body(&data), Ok(()));
        }

        /// JSON as a client writes it: known keys, values of every kind.
        #[test]
        fn paths_body_as_written(
            key in prop_oneof![
                Just("source"), Just("maxReaders"), Just("sourceOnDemand"), Just("recordDeleteAfter"),
                Just("recordMaxPartSize"), Just("srtReadPassphrase"), Just("forward"), Just("alwaysAvailableTracks"),
                Just("rtspUDPSourcePortRange"), Just("sourceOnDemandCloseAfter"), Just("rtspTransport"), Just("nosuch"),
            ],
            value in prop_oneof![
                "[0-9]{1,6}", "-[0-9]{1,3}", "[0-9]{1,3}\\.[0-9]{1,3}", "true|false|null", "\"[ -~]{0,30}\"",
                "\"[0-9]{1,3}(ms|s|m|h|d)\"", "\"[0-9]{1,4}[KMGT]B?\"", "\"rtsp://[a-z]{1,6}:[a-z]{1,6}@[a-z.]{1,10}/[a-z]{0,5}\"",
                "\\[[0-9, ]{0,20}\\]", "\\[\\{\"dest\":\"rtmp://[a-z]{1,8}/[a-z]{1,8}\"\\}\\]", "\\[\\{\"codec\":\"H264\"\\}\\]",
            ],
        ) {
            let body = format!("{{\"{key}\":{value}}}");
            prop_assert_eq!(paths_body(body.as_bytes()), Ok(()));
        }
    }

    /// The committed seeds of the `paths_body` fuzz target pass.
    #[test]
    fn paths_body_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/paths_body");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(paths_body(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 8, "only {replayed} seeds under {}", seeds.display());
    }
}
