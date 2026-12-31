//! `talk.tts:` (F12C3, D262): how a phrase is spoken on a camera. Every key is
//! the file's: a request chooses the text, the voice and the language and
//! nothing else.

use serde_norway::Value;

use super::ConfigError;
use super::yaml::{invalid, optional};

/// Which engine says a phrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtsChoice {
    /// FFmpeg's `flite` filter.
    Flite,
    /// The HTTP engine of `talk.tts.url`.
    Http,
}

/// `talk.tts:`; `None` is the default.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TtsSection {
    /// `talk.tts.engine`: `flite` or `http`; unset, flite when FFmpeg has it,
    /// else the HTTP engine when a URL is set.
    pub engine: Option<TtsChoice>,
    /// `talk.tts.url`: the HTTP engine's address, with `{text}`, `{voice}`
    /// and `{lang}`.
    pub url: Option<String>,
    /// `talk.tts.method`: `GET` or `POST`.
    pub method: Option<String>,
    /// `talk.tts.body`: a JSON body with the same placeholders.
    pub body: Option<String>,
    /// `talk.tts.headers`: sent to the engine (a token among them).
    pub headers: Vec<(String, String)>,
    /// `talk.tts.response_url`: the field of the engine's JSON answer that
    /// holds the audio's address.
    pub response_url: Option<String>,
    /// `talk.tts.voice`: the voice of a request that names none.
    pub voice: Option<String>,
    /// `talk.tts.lang`: the language of a request that names none.
    pub lang: Option<String>,
}

impl std::fmt::Debug for TtsSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("TtsSection")
            .field("engine", &self.engine)
            .field("method", &self.method)
            .field("headers", &headers)
            .field("voice", &self.voice)
            .field("lang", &self.lang)
            .finish_non_exhaustive()
    }
}

/// The keys of `talk.tts:`, in the order the documents list them.
pub const TTS_KEYS: [&str; 8] = ["engine", "url", "method", "body", "headers", "response_url", "voice", "lang"];

fn engine(value: &Value, path: &str) -> Result<Option<TtsChoice>, ConfigError> {
    match optional(value, path)?.as_deref() {
        None => Ok(None),
        Some("flite") => Ok(Some(TtsChoice::Flite)),
        Some("http") => Ok(Some(TtsChoice::Http)),
        Some(_) => Err(invalid(path, "flite or http")),
    }
}

fn method(value: &Value, path: &str) -> Result<Option<String>, ConfigError> {
    match optional(value, path)?.as_deref() {
        None => Ok(None),
        Some(m @ ("GET" | "POST")) => Ok(Some(m.to_owned())),
        Some(_) => Err(invalid(path, "GET or POST")),
    }
}

/// A voice or a language a request without one is given.
fn checked(value: &Value, path: &str, check: fn(&str) -> Result<(), String>) -> Result<Option<String>, ConfigError> {
    let Some(text) = optional(value, path)? else { return Ok(None) };
    check(&text).map_err(|why| ConfigError::Invalid(format!("talk.tts.{why}")))?;
    Ok(Some(text))
}

fn headers(value: &Value, path: &str) -> Result<Vec<(String, String)>, ConfigError> {
    let map = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Mapping(map) => map,
        _ => return Err(invalid(path, "a map of header names to values")),
    };
    let mut headers = Vec::new();
    for (name, value) in map {
        let name = name.as_str().ok_or_else(|| invalid(path, "a map of header names to values"))?;
        // The value is never echoed: a token is one.
        let value = optional(value, &format!("{path}.<header>"))?
            .ok_or_else(|| invalid(&format!("{path}.<header>"), "a value"))?;
        headers.push((name.to_owned(), value));
    }
    Ok(headers)
}

/// Reads `talk.tts.<key>` into `tts`; whether it is one of its keys.
pub(super) fn key(tts: &mut TtsSection, key: &str, value: &Value, path: &str) -> Result<bool, ConfigError> {
    match key {
        "engine" => tts.engine = engine(value, path)?,
        "url" => tts.url = optional(value, path)?,
        "method" => tts.method = method(value, path)?,
        "body" => tts.body = optional(value, path)?,
        "headers" => tts.headers = headers(value, path)?,
        "response_url" => tts.response_url = optional(value, path)?,
        "voice" => tts.voice = checked(value, path, oxrtc_core::tts::check_voice)?,
        "lang" => tts.lang = checked(value, path, oxrtc_core::tts::check_lang)?,
        _ => return Ok(false),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(yaml: &str) -> Result<(TtsSection, Vec<String>), ConfigError> {
        super::super::parse(yaml).map(|(config, warnings)| (config.talk.tts, warnings))
    }

    #[test]
    fn every_key_is_read() {
        let (tts, warnings) = parsed(
            "talk:\n  tts:\n    engine: http\n    url: http://tts.local/api?t={text}\n    method: POST\n    \
             body: '{\"q\":\"{text}\"}'\n    headers:\n      Authorization: Bearer s3cret\n    response_url: url\n    \
             voice: amy\n    lang: fr-CH\n",
        )
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(tts.engine, Some(TtsChoice::Http));
        assert_eq!(tts.url.as_deref(), Some("http://tts.local/api?t={text}"));
        assert_eq!(tts.method.as_deref(), Some("POST"));
        assert_eq!(tts.headers, [("Authorization".to_owned(), "Bearer s3cret".to_owned())]);
        assert_eq!((tts.voice.as_deref(), tts.lang.as_deref()), (Some("amy"), Some("fr-CH")));
        assert_eq!(tts.response_url.as_deref(), Some("url"));
        assert!(!format!("{tts:?}").contains("s3cret"));
        assert_eq!(parsed("talk:\n  tts:\n").unwrap().0, TtsSection::default());
    }

    #[test]
    fn the_keys_list_is_what_the_parser_reads() {
        for name in TTS_KEYS {
            assert!(key(&mut TtsSection::default(), name, &Value::Null, name).unwrap(), "{name}");
        }
        assert!(!key(&mut TtsSection::default(), "nope", &Value::Null, "nope").unwrap());
    }

    #[test]
    fn a_value_of_the_wrong_shape_is_refused_without_being_quoted() {
        for yaml in [
            "talk:\n  tts: flite\n",
            "talk:\n  tts:\n    engine: espeak\n",
            "talk:\n  tts:\n    method: PUT\n",
            "talk:\n  tts:\n    voice: a/b\n",
            "talk:\n  tts:\n    lang: e n\n",
            "talk:\n  tts:\n    headers: [s3cret]\n",
            "talk:\n  tts:\n    headers:\n      x-key: [s3cret]\n",
        ] {
            let error = parsed(yaml).unwrap_err().to_string();
            assert!(!error.contains("s3cret"), "{error}");
        }
        let (_, warnings) = parsed("talk:\n  tts:\n    speed: 2\n").unwrap();
        assert!(warnings.iter().any(|w| w.contains("talk.tts.speed")), "{warnings:?}");
    }
}
