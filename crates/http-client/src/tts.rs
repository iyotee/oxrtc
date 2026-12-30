//! Speech by an HTTP engine (F12C3, D262): the operator's URL, a template with
//! `{text}`, `{voice}` and `{lang}`, asked with GET or with a JSON POST, its
//! answer an audio file.
//!
//! Everything about the server is the configuration file's: a request chooses
//! the three values alone, each checked ([`SpeechRequest::check`]) and each
//! written where it can only be a value: percent-encoded in the URL (never in
//! its host: a placeholder there is refused at start), a JSON string's content
//! in the body. Redirects are not followed, the answer is capped, the whole
//! phrase has a deadline, and neither the URL nor a header is ever quoted in an
//! error or a log line.
//!
//! An engine that answers with the address of the audio rather than the audio
//! (Home Assistant's `/api/tts_get_url`) is read with `response_url`: the name
//! of the field of its JSON answer that holds the address. The headers go with
//! that second request only when it is to the same scheme, host and port.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use oxrtc_core::tts::{MAX_SPEECH_BYTES, SpeechRequest, TtsEngine, TtsError};
use oxrtc_core::{BoxFuture, CancellationToken};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use url::Url;

use crate::oneshot::{Call, CallError, CallerConfig, Fetched, HttpCaller};

/// How long one phrase may take, both requests together.
const DEADLINE: Duration = Duration::from_secs(15);
/// The longest JSON answer read for `response_url`.
const MAX_JSON: usize = 64 * 1024;
/// What is left as written in a URL: RFC 3986's unreserved characters.
const VALUE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// The HTTP engine of the configuration.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct HttpTtsSettings {
    /// The address, with `{text}`, `{voice}` and `{lang}`.
    pub url: String,
    /// `GET` or `POST`; `POST` when there is a body and none is named.
    pub method: Option<String>,
    /// The body of a POST: a JSON text with the same placeholders.
    pub body: Option<String>,
    /// Headers, `name` and `value` (a bearer token among them).
    pub headers: Vec<(String, String)>,
    /// The field of a JSON answer that holds the audio's address.
    pub response_url: Option<String>,
}

impl std::fmt::Debug for HttpTtsSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("HttpTtsSettings")
            .field("method", &self.method)
            .field("headers", &headers)
            .finish_non_exhaustive()
    }
}

/// The method the settings ask with.
fn method_of(settings: &HttpTtsSettings) -> Result<&'static str, String> {
    match settings.method.as_deref() {
        None if settings.body.is_some() => Ok("POST"),
        None => Ok("GET"),
        Some(m) if m.eq_ignore_ascii_case("get") && settings.body.is_none() => Ok("GET"),
        Some(m) if m.eq_ignore_ascii_case("get") => Err("method: GET carries no body".to_owned()),
        Some(m) if m.eq_ignore_ascii_case("post") => Ok("POST"),
        Some(_) => Err("method: GET or POST".to_owned()),
    }
}

/// Checks a URL template: `http` or `https`, a host written out (no
/// placeholder before the path), no user information.
///
/// # Errors
///
/// What is wrong, without the URL.
pub fn check_template(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .ok_or_else(|| "url: an http:// or https:// address".to_owned())?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains(['{', '}']) {
        return Err("url: the host is written out, {text}, {voice} and {lang} come after it".to_owned());
    }
    if authority.contains('@') {
        return Err("url: no user or password in it; put them in the headers (Authorization)".to_owned());
    }
    if url.chars().any(|c| c.is_control() || c == ' ' || c == '\\') {
        return Err("url: no space, backslash or control character; write them percent-encoded".to_owned());
    }
    Url::parse(&expand(url, |_| "x".to_owned())).map(|_| ()).map_err(|_| "url: not a URL".to_owned())
}

/// Checks the whole of the settings.
///
/// # Errors
///
/// What is wrong, naming the key without the URL or a header's value.
pub fn check_settings(settings: &HttpTtsSettings) -> Result<(), String> {
    check_template(&settings.url)?;
    method_of(settings)?;
    for (name, value) in &settings.headers {
        let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
        let reserved = ["host", "content-length", "connection", "user-agent", "transfer-encoding"];
        if name.is_empty() || !name.bytes().all(token) || reserved.iter().any(|r| name.eq_ignore_ascii_case(r)) {
            return Err("headers: a name that is not one, or one oxrtc writes itself".to_owned());
        }
        if value.chars().any(|c| c.is_control() && c != '\t') {
            return Err(format!("headers: {name}: a control character"));
        }
    }
    Ok(())
}

/// `template` with each `{text}`, `{voice}` and `{lang}` replaced by
/// `value(name)`, in one pass: what a value holds is never expanded again, and
/// any other brace stays.
fn expand(template: &str, value: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('{') {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let found = ["text", "voice", "lang"].into_iter().find_map(|name| {
            from.strip_prefix('{')
                .and_then(|r| r.strip_prefix(name))
                .and_then(|r| r.strip_prefix('}'))
                .map(|r| (name, r))
        });
        if let Some((name, after)) = found {
            out.push_str(&value(name));
            rest = after;
        } else {
            out.push('{');
            rest = from.get(1..).unwrap_or_default();
        }
    }
    out.push_str(rest);
    out
}

fn value_of<'a>(request: &'a SpeechRequest, name: &str) -> &'a str {
    match name {
        "text" => &request.text,
        "voice" => request.voice.as_deref().unwrap_or_default(),
        _ => request.lang.as_deref().unwrap_or_default(),
    }
}

/// The URL that asks for `request`.
fn target(template: &str, request: &SpeechRequest) -> Result<Url, TtsError> {
    // A segment that becomes "." or ".." would be normalised away: another
    // path than the operator wrote.
    let path = template.split(['?', '#']).next().unwrap_or_default();
    let dots = path.split('/').skip(3).map(|segment| expand(segment, |name| value_of(request, name).to_owned()));
    if path.contains('{') && dots.into_iter().any(|segment| segment == "." || segment == "..") {
        return Err(TtsError::Invalid("text: '.' and '..' cannot be a part of the engine's path".to_owned()));
    }
    let url = expand(template, |name| utf8_percent_encode(value_of(request, name), VALUE).to_string());
    Url::parse(&url).map_err(|_| TtsError::Unavailable("talk.tts.url: not a URL".to_owned()))
}

/// The JSON body that asks for `request`: each placeholder is the content of a
/// string, escaped.
fn body(template: &str, request: &SpeechRequest) -> String {
    expand(template, |name| {
        let quoted = serde_json::Value::String(value_of(request, name).to_owned()).to_string();
        quoted.get(1..quoted.len().saturating_sub(1)).unwrap_or_default().to_owned()
    })
}

/// Whether two URLs are of one server: scheme, host and port.
fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme() && a.host_str() == b.host_str() && a.port_or_known_default() == b.port_or_known_default()
}

/// A refused or broken request, told without its URL.
fn call_error(error: CallError) -> TtsError {
    TtsError::Failed(format!("the speech engine: {error}"))
}

/// The body of a successful answer within the cap.
fn whole(answer: Fetched, cap: usize) -> Result<Vec<u8>, TtsError> {
    if !(200..300).contains(&answer.status) {
        let hint = if (300..400).contains(&answer.status) { " (set the URL to where it redirects)" } else { "" };
        return Err(TtsError::Failed(format!("the speech engine answered {}{hint}", answer.status)));
    }
    if answer.too_long {
        return Err(TtsError::Failed(format!("the speech engine sent more than {cap} bytes")));
    }
    Ok(answer.body)
}

/// Audio, by its first bytes: a page or a JSON error sent with `200` is not
/// given to a player.
fn audio(body: Vec<u8>) -> Result<Bytes, TtsError> {
    let text = body.iter().find(|b| !b.is_ascii_whitespace()).is_some_and(|b| matches!(b, b'{' | b'<' | b'['));
    if body.is_empty() || text {
        return Err(TtsError::Failed("the speech engine did not answer with audio".to_owned()));
    }
    Ok(Bytes::from(body))
}

/// The HTTP engine.
pub struct HttpTts {
    settings: Arc<HttpTtsSettings>,
    caller: Arc<HttpCaller>,
}

impl std::fmt::Debug for HttpTts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpTts").field("settings", &self.settings).finish_non_exhaustive()
    }
}

impl HttpTts {
    /// An engine for `settings`, which [`check_settings`] accepts.
    ///
    /// # Errors
    ///
    /// What [`check_settings`] refuses.
    pub fn new(settings: HttpTtsSettings) -> Result<Self, String> {
        check_settings(&settings)?;
        let caller =
            HttpCaller::new(CallerConfig { connect_timeout: Duration::from_secs(5), ..CallerConfig::default() });
        Ok(Self { settings: Arc::new(settings), caller: Arc::new(caller) })
    }

    async fn say(settings: &HttpTtsSettings, caller: &HttpCaller, request: SpeechRequest) -> Result<Bytes, TtsError> {
        request.check().map_err(TtsError::Invalid)?;
        let url = target(&settings.url, &request)?;
        let method = method_of(settings).map_err(TtsError::Unavailable)?;
        let mut headers = settings.headers.clone();
        let sent = settings.body.as_deref().map(|template| body(template, &request));
        if sent.is_some() && !headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-type")) {
            headers.push(("content-type".to_owned(), "application/json".to_owned()));
        }
        let call = Call {
            method: method.to_owned(),
            url: url.clone(),
            headers,
            body: Bytes::from(sent.unwrap_or_default()),
            deadline: DEADLINE,
        };
        let cap = if settings.response_url.is_some() { MAX_JSON } else { MAX_SPEECH_BYTES };
        let answer = whole(caller.fetch(&call, cap).await.map_err(call_error)?, cap)?;
        let Some(field) = &settings.response_url else { return audio(answer) };
        let address = serde_json::from_slice::<serde_json::Value>(&answer)
            .ok()
            .and_then(|json| json.get(field).and_then(|v| v.as_str()).map(str::to_owned))
            .ok_or_else(|| TtsError::Failed(format!("the speech engine's answer has no field {field}")))?;
        let next = url.join(&address).map_err(|_| TtsError::Failed("the speech engine named no address".into()))?;
        let headers = if same_origin(&url, &next) { settings.headers.clone() } else { Vec::new() };
        let call = Call { method: "GET".into(), url: next, headers, body: Bytes::new(), deadline: DEADLINE };
        let answer = caller.fetch(&call, MAX_SPEECH_BYTES).await.map_err(call_error)?;
        audio(whole(answer, MAX_SPEECH_BYTES)?)
    }
}

impl TtsEngine for HttpTts {
    fn name(&self) -> &'static str {
        "http"
    }

    fn synthesize(
        &self,
        request: SpeechRequest,
        cancel: CancellationToken,
    ) -> BoxFuture<'static, Result<Bytes, TtsError>> {
        let (settings, caller) = (self.settings.clone(), self.caller.clone());
        Box::pin(async move {
            let said = tokio::time::timeout(DEADLINE, Self::say(&settings, &caller, request));
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(TtsError::Failed("cancelled".into())),
                said = said => said.map_err(|_| TtsError::Failed(format!("the speech engine took more than {DEADLINE:?}")))?,
            }
        })
    }
}

/// The harness of the `tts_request` fuzz target and its proptest twin: the
/// checks and both expansions, never a panic, never another host, always a
/// body that is JSON when the template is.
#[cfg(any(test, feature = "fuzzing"))]
pub fn fuzz_expand(text: &str, voice: &str, lang: &str) {
    let request = SpeechRequest {
        text: text.to_owned(),
        voice: (!voice.is_empty()).then(|| voice.to_owned()),
        lang: (!lang.is_empty()).then(|| lang.to_owned()),
    };
    let json = r#"{"input":"{text}","voice":"{voice}","language":"{lang}"}"#;
    let sent = body(json, &request);
    let parsed: Option<serde_json::Value> = serde_json::from_str(&sent).ok();
    let input = parsed.as_ref().and_then(|v| v.get("input")).and_then(|v| v.as_str());
    assert!(input == Some(text), "the body says the phrase and nothing else");
    if request.check().is_err() {
        return;
    }
    let template = "http://tts.invalid:5002/say/{lang}/{text}?voice={voice}&text={text}#end";
    if let Ok(url) = target(template, &request) {
        assert!(url.host_str() == Some("tts.invalid") && url.port() == Some(5002), "another server");
        assert!(url.path().starts_with("/say/"), "another path");
        assert!(url.path_segments().is_some_and(|s| s.count() == 3), "a segment more or less");
    }
}

#[cfg(test)]
#[path = "tts_tests.rs"]
mod tests;
