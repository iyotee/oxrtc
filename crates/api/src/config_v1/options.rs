//! The per-stream options of `/api/v1/config/streams`, and the one place a
//! lane adds its own (F21G3).
//!
//! A stream's configuration object is its `sources` plus one key per entry of
//! [`OPTIONS`]. A lane that gives a stream a new setting (the regex path, the
//! always-available stream, recording, forwarding, the hooks) writes one
//! [`StreamOption`] and adds it to the slice: the routes, the validation, the
//! history, the rollback and the file all follow without this step being
//! edited again.

use serde_json::Value;

use crate::ApiState;

/// The longest a preload's query may be (go2rtc's is `video&audio=opus`).
const MAX_PRELOAD_QUERY: usize = 256;

/// One setting a stream carries besides its sources.
pub(crate) trait StreamOption: Sync {
    /// The key it has in the object: lower case, one word or snake_case.
    fn name(&self) -> &'static str;

    /// What the key means and its type, for the validation's answer.
    fn describes(&self) -> &'static str;

    /// Whether `value` is acceptable: an error names what is wrong, never the
    /// value. Nothing is changed.
    fn validate(&self, value: &Value) -> Result<(), String>;

    /// Its value on `stream` now; `None` when the stream has none.
    fn read(&self, state: &ApiState, stream: &str) -> Option<Value>;

    /// Gives `stream` the value (already validated), or none when `None`.
    /// Cannot fail: whatever might fail is [`Self::validate`]'s.
    fn apply(&self, state: &ApiState, stream: &str, value: Option<&Value>);

    /// Writes the value into the configuration file (the section it belongs
    /// to); `None` removes it. Only called when the file may be written.
    fn persist<'a>(
        &'a self,
        state: &'a ApiState,
        stream: &'a str,
        value: Option<&'a Value>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), crate::routes::Fail>> + Send + 'a>>;
}

/// Every option of a stream, in the order its keys are shown.
pub(crate) static OPTIONS: &[&dyn StreamOption] = &[&Preload];

/// The option named `key`.
pub(crate) fn find(key: &str) -> Option<&'static dyn StreamOption> {
    OPTIONS.iter().copied().find(|option| option.name() == key)
}

/// `preload`: the medias a stream is held open for with no viewer
/// (go2rtc's `preload:`, `PUT /api/preload`), as the query `video&audio`.
/// Held in a task of its own that asks again until the camera answers, as the
/// configuration's are: setting it never waits for the camera.
struct Preload;

impl StreamOption for Preload {
    fn name(&self) -> &'static str {
        "preload"
    }

    fn describes(&self) -> &'static str {
        "string: the medias to hold open, a query such as \"video&audio\" (empty: any track)"
    }

    fn validate(&self, value: &Value) -> Result<(), String> {
        let Value::String(query) = value else {
            return Err("preload must be a string".to_owned());
        };
        if query.len() > MAX_PRELOAD_QUERY {
            return Err(format!("preload is longer than {MAX_PRELOAD_QUERY} bytes"));
        }
        // Only what go2rtc stores in its file (`stored_query`): any other key
        // would be kept in the file and read by nothing.
        let named = query.trim_start_matches('?').split('&').filter(|p| !p.is_empty());
        if named.clone().any(|pair| !matches!(pair.split('=').next(), Some("video" | "audio" | "microphone"))) {
            return Err("preload may only name video, audio and microphone".to_owned());
        }
        oxrtc_core::Want::from_query(query).map(|_| ()).map_err(|_| "preload is not a media query".to_owned())
    }

    fn read(&self, state: &ApiState, stream: &str) -> Option<Value> {
        state.preloads.query_of(stream).map(Value::String)
    }

    fn apply(&self, state: &ApiState, stream: &str, value: Option<&Value>) {
        match value {
            Some(Value::String(query)) if state.preloads.query_of(stream).as_deref() != Some(query.as_str()) => {
                let stop = state.config_v1.stop.clone();
                state.hold_preloads(vec![(stream.to_owned(), query.clone())], &stop);
            }
            Some(_) => {}
            None => {
                state.preloads.release(stream);
            }
        }
    }

    fn persist<'a>(
        &'a self,
        state: &'a ApiState,
        stream: &'a str,
        value: Option<&'a Value>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), crate::routes::Fail>> + Send + 'a>> {
        Box::pin(async move {
            let query = value.and_then(Value::as_str);
            crate::config_file::persist_preload(state, stream, query).await
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn preload_takes_a_media_query_and_nothing_else() {
        let option = find("preload").unwrap();
        assert!(option.validate(&json!("video&audio")).is_ok());
        assert!(option.validate(&json!("")).is_ok());
        assert!(option.validate(&json!(true)).is_err());
        assert!(option.validate(&json!("x".repeat(300))).is_err());
        assert!(find("nothing").is_none());
    }

    #[test]
    fn a_refusal_names_the_key_and_never_the_value() {
        let option = find("preload").unwrap();
        let message = option.validate(&json!("video&queue=planted-secret-9")).unwrap_err();
        assert!(!message.contains("planted-secret-9"), "{message}");
        assert!(message.starts_with("preload"), "{message}");
    }

    #[test]
    fn the_keys_are_unique_and_never_collide_with_the_objects_own() {
        let mut names: Vec<_> = OPTIONS.iter().map(|o| o.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), OPTIONS.len());
        for reserved in ["name", "sources", "etag"] {
            assert!(!names.contains(&reserved), "{reserved} is the object's own key");
        }
    }
}
