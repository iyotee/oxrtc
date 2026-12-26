//! A stream's configuration object, as `/api/v1/config/streams` reads and
//! writes it, and its ETag (F21G3).

use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hash, Hasher, RandomState};

use serde_json::{Map, Value};

use super::options;
use crate::ApiState;

/// A body larger than this is refused, as every request of this API.
pub(crate) const MAX_BODY: usize = 256 * 1024;

/// What is wrong with an object: names the key, never the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Invalid(pub(crate) String);

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A stream's configuration: its sources, exactly as they run (a password
/// in them included, never shown: [`Self::view`] redacts), and its options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StreamConfig {
    pub(crate) sources: Vec<String>,
    pub(crate) options: BTreeMap<String, Value>,
}

impl StreamConfig {
    /// The configuration `name` has now; `None` when there is no such stream.
    pub(crate) fn of(state: &ApiState, name: &str) -> Option<Self> {
        let stream = state.hub.get(name)?;
        let sources = stream.persistent_specs().iter().map(|spec| spec.expose().to_owned()).collect();
        let options = options::OPTIONS
            .iter()
            .filter_map(|option| Some((option.name().to_owned(), option.read(state, name)?)))
            .collect();
        Some(Self { sources, options })
    }

    /// The object a body holds, for the stream `name`. Strict: a key that is
    /// not `name` (this stream's own), `sources` or an option is refused.
    pub(crate) fn from_json(name: &str, body: &Value) -> Result<Self, Invalid> {
        let Value::Object(map) = body else {
            return Err(Invalid("the body must be a JSON object".to_owned()));
        };
        let mut config = Self::default();
        for (key, value) in map {
            match key.as_str() {
                "name" => {
                    if value.as_str() != Some(name) {
                        return Err(Invalid("name is not the stream's name in the path".to_owned()));
                    }
                }
                "sources" => config.sources = sources_of(value)?,
                other => {
                    let Some(option) = options::find(other) else {
                        return Err(Invalid(format!("unknown key {}", shown(other))));
                    };
                    option.validate(value).map_err(Invalid)?;
                    config.options.insert(other.to_owned(), value.clone());
                }
            }
        }
        Ok(config)
    }

    /// The object as a JSON value, sources as they run: the base a merge
    /// patch is applied on, never an answer.
    pub(crate) fn secret_json(&self, name: &str) -> Value {
        self.json(name, self.sources.iter().cloned().map(Value::String).collect())
    }

    /// The object as the API shows it: every source redacted.
    pub(crate) fn view(&self, name: &str) -> Value {
        // The same form `GET /api/streams` lists, so that a source sent back
        // as it was read is given its password again (`restore_redacted`).
        let redacted = self
            .sources
            .iter()
            .map(|source| match oxrtc_core::SourceSpec::parse(source) {
                Ok(spec) => Value::String(spec.redacted()),
                Err(_) => Value::String(oxrtc_core::spec::redact(source)),
            })
            .collect();
        self.json(name, redacted)
    }

    fn json(&self, name: &str, sources: Vec<Value>) -> Value {
        let mut map = Map::new();
        map.insert("name".to_owned(), Value::String(name.to_owned()));
        map.insert("sources".to_owned(), Value::Array(sources));
        for (key, value) in &self.options {
            map.insert(key.clone(), value.clone());
        }
        Value::Object(map)
    }

    /// The keys whose value differs between `self` and `other`.
    pub(crate) fn keys_differing(&self, other: &Self) -> Vec<String> {
        let mut keys = Vec::new();
        if self.sources != other.sources {
            keys.push("sources".to_owned());
        }
        for key in self.options.keys().chain(other.options.keys()) {
            if self.options.get(key) != other.options.get(key) && !keys.contains(key) {
                keys.push(key.clone());
            }
        }
        keys
    }
}

/// The sources of a body: strings, at least one.
fn sources_of(value: &Value) -> Result<Vec<String>, Invalid> {
    let Value::Array(items) = value else {
        return Err(Invalid("sources must be an array of strings".to_owned()));
    };
    items
        .iter()
        .map(|item| {
            item.as_str().map(str::to_owned).ok_or_else(|| Invalid("sources must be an array of strings".to_owned()))
        })
        .collect()
}

/// A key of a body as a message shows it: bounded and printable.
fn shown(key: &str) -> String {
    let printable: String = key.chars().filter(|c| !c.is_control()).take(40).collect();
    format!("\"{printable}\"")
}

/// The keyed hash behind every ETag of this server: the key is drawn at
/// start, so a tag shows nothing of a password inside the object (a plain
/// hash of `rtsp://user:pass@camera/` would let a reader of the tag try
/// passwords offline), and a tag from an earlier run is simply stale.
#[derive(Debug, Default)]
pub(crate) struct Tagger(RandomState);

impl Tagger {
    /// The ETag of `name`'s configuration: a strong validator, quoted.
    pub(crate) fn etag(&self, name: &str, config: &StreamConfig) -> String {
        let mut hasher = self.0.build_hasher();
        name.hash(&mut hasher);
        config.sources.hash(&mut hasher);
        for (key, value) in &config.options {
            key.hash(&mut hasher);
            value.to_string().hash(&mut hasher);
        }
        format!("\"{:016x}\"", hasher.finish())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_object_has_the_keys_of_its_options_and_nothing_else() {
        let ok = StreamConfig::from_json("cam", &json!({"name":"cam","sources":["fake:a"],"preload":"video"})).unwrap();
        assert_eq!(ok.sources, ["fake:a"]);
        assert_eq!(ok.options["preload"], "video");
        for (body, key) in
            [(json!({"sources":["a"],"colour":"red"}), "colour"), (json!({"sources":["a"],"etag":"x"}), "etag")]
        {
            let error = StreamConfig::from_json("cam", &body).unwrap_err();
            assert!(error.0.contains(key), "{error}");
        }
        assert!(StreamConfig::from_json("cam", &json!({"name":"other","sources":[]})).is_err());
        assert!(StreamConfig::from_json("cam", &json!([1])).is_err());
        assert!(StreamConfig::from_json("cam", &json!({"sources":"a"})).is_err());
        assert!(StreamConfig::from_json("cam", &json!({"sources":[1]})).is_err());
    }

    #[test]
    fn a_view_redacts_every_source_and_a_refusal_never_echoes_a_value() {
        let config = StreamConfig { sources: vec!["rtsp://admin:hunter2@cam/x".to_owned()], ..Default::default() };
        let shown = config.view("cam").to_string();
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("***"));
        assert!(config.secret_json("cam").to_string().contains("hunter2"));
        let error = StreamConfig::from_json("cam", &json!({"sources":["a"],"k-hunter2":1})).unwrap_err();
        assert!(error.0.contains("k-hunter2"), "a key is named: {error}");
    }

    #[test]
    fn the_etag_follows_the_content_and_hides_it() {
        let tagger = Tagger::default();
        let one = StreamConfig { sources: vec!["rtsp://u:p1@h/x".to_owned()], ..Default::default() };
        let other = StreamConfig { sources: vec!["rtsp://u:p2@h/x".to_owned()], ..Default::default() };
        assert_ne!(tagger.etag("c", &one), tagger.etag("c", &other), "a changed password is a change");
        assert_eq!(tagger.etag("c", &one), tagger.etag("c", &one.clone()));
        assert_ne!(tagger.etag("c", &one), tagger.etag("d", &one));
        assert_ne!(Tagger::default().etag("c", &one), tagger.etag("c", &one), "the key is drawn per server");
        let tag = tagger.etag("c", &one);
        assert!(tag.starts_with('"') && tag.ends_with('"') && tag.len() == 18, "{tag}");
    }

    #[test]
    fn differing_keys_say_what_changed() {
        let a = StreamConfig { sources: vec!["x".into()], options: [("preload".to_owned(), json!("video"))].into() };
        let b = StreamConfig { sources: vec!["x".into()], options: BTreeMap::new() };
        assert_eq!(a.keys_differing(&b), ["preload"]);
        assert_eq!(a.keys_differing(&a), Vec::<String>::new());
        let c = StreamConfig { sources: vec!["y".into()], options: a.options.clone() };
        assert_eq!(a.keys_differing(&c), ["sources"]);
    }
}
