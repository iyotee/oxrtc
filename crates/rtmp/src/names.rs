//! How an RTMP address reaches a stream (D204).
//!
//! A client gives three things: the application of its `connect` (`app`, or
//! the path of its `tcUrl`), the key of its `publish` or `play`, and a query on
//! either, where OBS and FFmpeg put credentials. The references read them
//! differently, measured on go2rtc 1.9.15 and MediaMTX 1.21.3 (D204):
//!
//! | Address | go2rtc | MediaMTX | oxrtc, in this order |
//! |---|---|---|---|
//! | `rtmp://h/cam` | `cam` | `cam` | `cam` |
//! | `rtmp://h/live/cam` | `live` | `live/cam` | `live/cam`, `live`, `cam` |
//! | OBS: server `rtmp://h/live`, key `cam` | `live` | `live/cam` | `live/cam`, `live`, `cam` |
//!
//! The function returns the candidates, most specific first, and lets the
//! caller (which knows the hub) take the first that is a stream, or else the
//! first it may create: a go2rtc configuration whose streams are `live` or
//! `cam` works as before, and a MediaMTX one whose paths are `live/cam` too.
//! The query's `user` and `pass` are taken out for authentication and never
//! kept in the rest.

use oxrtc_core::paths::validate_stream_name;

use crate::command::ConnectInfo;

/// The longest name a candidate may have, in characters.
pub const MAX_NAME: usize = 128;
/// The longest query kept, in characters.
const MAX_QUERY: usize = 2048;

/// Where a client's address leads, before the hub is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The stream names it may mean, most specific first, each valid and at
    /// most [`MAX_NAME`] characters.
    pub candidates: Vec<String>,
    /// What the client asks of the stream beyond its name (`video=h264`,
    /// `queue=live`), without `user` and `pass`; no leading `?`.
    pub query: String,
    /// The user name the address carries, percent-decoded.
    pub user: Option<String>,
    /// The password the address carries, percent-decoded. Never logged.
    pub pass: Option<String>,
}

/// Why an address names nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    /// No application and no key.
    #[error("the address has no stream name")]
    Empty,
    /// Nothing the address spells is a valid name (the reason is not given: it
    /// would quote the key).
    #[error("the address names no valid stream")]
    Invalid,
    /// The query is longer than the bound.
    #[error("the query is too long")]
    QueryTooLong,
}

/// The application of a `connect`: its `app`, else the path of its `tcUrl`
/// (`rtmp://host:1935/live` is `live`).
#[must_use]
pub fn application(info: &ConnectInfo) -> String {
    if !info.app.is_empty() {
        return info.app.clone();
    }
    let rest = info.tc_url.split_once("://").map_or(info.tc_url.as_str(), |(_, rest)| rest);
    rest.split_once('/').map(|(_, path)| path.to_owned()).unwrap_or_default()
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let hex = |offset: usize| bytes.get(at + offset).and_then(|b| char::from(*b).to_digit(16));
        match (byte, hex(1), hex(2)) {
            (b'%', Some(high), Some(low)) => {
                out.push(u8::try_from(high * 16 + low).unwrap_or(b'%'));
                at += 3;
            }
            (b'+', ..) => {
                out.push(b' ');
                at += 1;
            }
            _ => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Resolves the application and the key of a client.
///
/// # Errors
///
/// [`NameError`].
pub fn resolve(app: &str, key: &str) -> Result<Target, NameError> {
    let (app, app_query) = app.split_once('?').unwrap_or((app, ""));
    let (key, key_query) = key.split_once('?').unwrap_or((key, ""));
    let (app, key) = (app.trim_matches('/'), key.trim_matches('/'));
    if app.is_empty() && key.is_empty() {
        return Err(NameError::Empty);
    }
    let mut names: Vec<String> = Vec::new();
    match (app.is_empty(), key.is_empty()) {
        (false, false) => names.extend([format!("{app}/{key}"), app.to_owned(), key.to_owned()]),
        (false, true) => names.push(app.to_owned()),
        _ => names.push(key.to_owned()),
    }
    let mut candidates: Vec<String> = Vec::new();
    for name in names {
        if name.chars().count() <= MAX_NAME && validate_stream_name(&name).is_ok() && !candidates.contains(&name) {
            candidates.push(name);
        }
    }
    if candidates.is_empty() {
        return Err(NameError::Invalid);
    }
    if app_query.len() + key_query.len() > MAX_QUERY {
        return Err(NameError::QueryTooLong);
    }
    let (mut user, mut pass, mut rest) = (None, None, Vec::new());
    // The key's own query first: it is what a user typed last.
    for pair in key_query.split('&').chain(app_query.split('&')).filter(|pair| !pair.is_empty()) {
        match pair.split_once('=').unwrap_or((pair, "")) {
            ("user", value) => user = user.or_else(|| Some(percent_decode(value))),
            ("pass", value) => pass = pass.or_else(|| Some(percent_decode(value))),
            _ => rest.push(pair),
        }
    }
    Ok(Target { candidates, query: rest.join("&"), user, pass })
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
