//! The authenticated HTTP of an XProtect session (F29 WH3): the login, the
//! bearer it gives, and every call of the session made with it. A call
//! answered `401` is made once more with a fresh login; a second `401` is an
//! authentication failure.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use oxrtc_core::{PeerError, Secret};
use oxrtc_rest::{RequestBuilder, RestError, RestResponse};
use serde_json::Value;
use tokio::time::Instant;

use super::http::Http;
use super::milestone_session::RENEW_RETRY;
use super::milestone_wire::{SESSION_PATH, TOKEN_PATH, Token, parse_token, token_form};
use super::whep_wire::{refusal, transport};

/// How a call is made.
#[derive(Debug, Clone, Copy)]
pub enum Verb {
    Get,
    Post,
    Patch,
    Delete,
}

/// The token in force and when it was issued.
struct Held {
    token: Token,
    issued: Instant,
}

/// One session's way to the gateway.
pub struct Api {
    login: Http,
    http: Http,
    base: String,
    username: String,
    password: Secret,
    held: Mutex<Option<Held>>,
}

impl Api {
    /// An API at `base` (`https://host/api`, no trailing slash); `login` is
    /// the client of the token endpoint (its answers are bounded tighter than
    /// the session's), `http` the client of everything else.
    pub fn new(login: Http, http: Http, base: &str, username: String, password: Secret) -> Self {
        Self { login, http, base: base.trim_end_matches('/').to_owned(), username, password, held: Mutex::new(None) }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// Logs in and holds the token it gives.
    pub async fn renew(&self) -> Result<Secret, PeerError> {
        let form = token_form(&self.username, self.password.expose());
        let request = self
            .login
            .client
            .post(&self.url(TOKEN_PATH))
            .map(|r| self.login.with_headers(r).form_body(&form))
            .map_err(|e| transport(e, "the login"))?;
        let response = request.send().await.map_err(|e| transport(e, "the login"))?;
        match response.status {
            200 => {}
            // The identity provider answers a wrong password `400 invalid_grant`.
            400 | 401 | 403 => return Err(PeerError::Auth),
            other => return Err(refusal(other, "the login")),
        }
        let token = parse_token(&response.body)?;
        let access = token.access.clone();
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = Some(Held { token, issued: Instant::now() });
        Ok(access)
    }

    /// The bearer in force, logging in when there is none.
    pub async fn bearer(&self) -> Result<Secret, PeerError> {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|h| h.token.access.clone());
        match held {
            Some(access) => Ok(access),
            None => self.renew().await,
        }
    }

    /// When the token in force should be replaced: a minute before it ends,
    /// or halfway for a short life.
    pub fn renew_at(&self) -> Option<Instant> {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.as_ref().map(|h| {
            let life = h.token.life;
            h.issued + life - life.min(Duration::from_secs(60)).min(life / 2)
        })
    }

    /// How long after a renewal that did not get through the next try is made:
    /// a quarter of the token's life, at most [`RENEW_RETRY`], so that one fits
    /// before the token the session holds ends.
    pub fn retry_after(&self) -> Duration {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.as_ref().map_or(RENEW_RETRY, |h| (h.token.life / 4).min(RENEW_RETRY))
    }

    fn build(
        &self,
        verb: Verb,
        path: &str,
        bearer: &Secret,
        body: Option<&Value>,
    ) -> Result<RequestBuilder<'_>, RestError> {
        let url = self.url(path);
        let client = &self.http.client;
        let request = match verb {
            Verb::Get => client.get(&url)?,
            Verb::Post => client.post(&url)?,
            Verb::Patch => client.patch(&url)?,
            Verb::Delete => client.delete(&url)?,
        };
        let request = self.http.with_headers(request).bearer(bearer.expose())?;
        match body {
            Some(body) => request.json_body(body),
            None => Ok(request),
        }
    }

    /// Makes the call, once more after a fresh login if it was refused `401`.
    /// The status is the caller's to read, except that a refusal that
    /// survives the fresh login is [`PeerError::Auth`].
    pub async fn call(
        &self,
        verb: Verb,
        path: &str,
        body: Option<&Value>,
        doing: &str,
    ) -> Result<RestResponse, PeerError> {
        let bearer = self.bearer().await?;
        let first = self.build(verb, path, &bearer, body).map_err(|e| transport(e, doing))?;
        let response = first.send().await.map_err(|e| transport(e, doing))?;
        if response.status != 401 {
            return Ok(response);
        }
        let fresh = self.renew().await?;
        let again = self.build(verb, path, &fresh, body).map_err(|e| transport(e, doing))?;
        let response = again.send().await.map_err(|e| transport(e, doing))?;
        if response.status == 401 { Err(PeerError::Auth) } else { Ok(response) }
    }

    /// The path of one session.
    pub fn session_path(id: &str) -> String {
        format!("{SESSION_PATH}/{id}")
    }
}
