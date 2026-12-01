//! The harness of the `login_request` fuzz target (D58).

use axum::http::{HeaderMap, HeaderValue, header};

use crate::auth::Login;
use crate::session::{LoginLimits, MAX_PRESENTED, SESSION_COOKIE, Sessions, presented};

/// A request's `Cookie` header and a login's body (the bytes before and
/// after the first line end) through what reads them: a body is a token or
/// a user name and password, each within its bound, or nothing; the session
/// cookies read are at most [`MAX_PRESENTED`], none holds a `;`, none names a
/// session when none is open; with a session open and its cookie written
/// first, the same header names it, and no more once it is closed.
pub fn login_request(data: &[u8]) -> Result<(), String> {
    let (cookie, body) = match data.iter().position(|b| *b == b'\n') {
        Some(at) => (data.get(..at).unwrap_or_default(), data.get(at + 1..).unwrap_or_default()),
        None => (data, &[][..]),
    };
    match crate::login::parse_login(body) {
        Ok(Login::Token(token)) if token.is_empty() || token.len() > 1024 => {
            return Err(format!("a token of {} bytes taken", token.len()));
        }
        Ok(Login::Password { username, password }) if username.len() > 1024 || password.len() > 1024 => {
            return Err("a user name or password past its bound taken".into());
        }
        _ => {}
    }
    let Ok(value) = HeaderValue::from_bytes(cookie) else { return Ok(()) };
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, value);
    let read = presented(&headers);
    if read.len() > MAX_PRESENTED {
        return Err(format!("{} session cookies read", read.len()));
    }
    if let Some(bad) = read.iter().find(|v| v.contains(';')) {
        return Err(format!("a cookie value across pairs: {bad:?}"));
    }
    let sessions = Sessions::new(LoginLimits::default());
    let now = std::time::Instant::now();
    if let Some(taken) = read.iter().find(|v| sessions.touch(v, now)) {
        return Err(format!("{taken:?} named a session when none is open"));
    }
    let id = sessions.open(now).ok_or("no randomness")?;
    let Ok(text) = std::str::from_utf8(cookie) else { return Ok(()) };
    let Ok(first) = HeaderValue::from_str(&format!("{SESSION_COOKIE}={id}; {text}")) else { return Ok(()) };
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, first);
    let named = |sessions: &Sessions| presented(&headers).iter().any(|v| sessions.touch(v, now));
    // A header past its bound is not read at all.
    if headers.get(header::COOKIE).is_some_and(|v| v.len() <= 8 * 1024) && !named(&sessions) {
        return Err(format!("the open session not found first in {text:?}"));
    }
    sessions.close(&id);
    if named(&sessions) {
        return Err("a closed session still named".into());
    }
    Ok(())
}
