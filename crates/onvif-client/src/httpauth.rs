//! The HTTP layer of the authentication ladder (`OVB1`): answering a `401`
//! with HTTP Digest (MD5, SHA-256) or Basic, through `http-auth` (the client
//! `retina` and `oxrtc-http-client` already use).
//!
//! Cameras mix this with WS-Security in every combination (Hikvision and
//! Dahua ask for both, others for either alone), so this layer does only
//! what a `401` with a challenge asks for and hands every other answer back
//! untouched: a `401` with no challenge, or one this client cannot answer,
//! is the ladder's to read (it moves on to WS-Security), and a challenge
//! answered and refused again is [`SourceError::Auth`] at once (no loop).
//!
//! The answered challenge is kept, so the next request carries its
//! `Authorization` without a `401` round trip (a camera's Digest nonce
//! lives for minutes); a stale nonce is answered once from the new
//! challenge. The credential is never logged: [`Credentials`] prints
//! redacted.

use std::sync::{Mutex, PoisonError};

use bytes::Bytes;
use http::HeaderValue;
use http_auth::{PasswordClient, PasswordParams};
use oxrtc_core::SourceError;

use crate::http::{Reply, SoapTransport};

/// A user and password for one device, from the URL's user information.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    user: String,
    password: String,
}

impl Credentials {
    /// A credential pair.
    #[must_use]
    pub fn new(user: impl Into<String>, password: impl Into<String>) -> Self {
        Self { user: user.into(), password: password.into() }
    }

    /// The user name.
    #[must_use]
    pub fn user(&self) -> &str {
        &self.user
    }

    /// The password, for WS-Security and HTTP authentication only.
    #[must_use]
    pub fn password(&self) -> &str {
        &self.password
    }
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials").field("user", &"<redacted>").field("password", &"<redacted>").finish()
    }
}

/// The HTTP-level authentication of one device: what its last accepted
/// `401` challenge asked for.
pub struct HttpAuth {
    creds: Option<Credentials>,
    client: Mutex<Option<PasswordClient>>,
}

impl HttpAuth {
    /// Authentication with `creds`, or none (`None`: a `401` is handed back).
    #[must_use]
    pub fn new(creds: Option<Credentials>) -> Self {
        Self { creds, client: Mutex::new(None) }
    }

    /// Whether a challenge has been answered (the camera wants HTTP-level
    /// authentication and a kept answer is in use).
    #[must_use]
    pub fn engaged(&self) -> bool {
        self.lock().is_some()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<PasswordClient>> {
        self.client.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Posts `envelope` and answers the device's HTTP challenge when it
    /// sends one.
    ///
    /// # Errors
    /// [`SourceError::Auth`] when the device refuses the credential after
    /// the challenge was answered; the transport's own errors otherwise.
    pub async fn post(
        &self,
        transport: &SoapTransport,
        path: &str,
        soap_action: &str,
        envelope: Bytes,
    ) -> Result<Reply, SourceError> {
        let target = transport.target(path).await?;
        let kept = self.authorize(&target, &envelope)?;
        let reply = transport.send(path, soap_action, envelope.clone(), kept.clone()).await?;
        if reply.status != 401 {
            return Ok(reply);
        }
        let Some(creds) = &self.creds else { return Ok(reply) };
        let Some(mut client) = challenge(&reply.www_authenticate) else {
            // No challenge, or none this client answers: the ladder's.
            return Ok(reply);
        };
        let answer = respond(&mut client, creds, &target, &envelope)?;
        let second = transport.send(path, soap_action, envelope, Some(answer)).await?;
        if second.status == 401 {
            *self.lock() = None;
            // A `401` that carries no challenge the second time is not a
            // refusal of this credential (the camera may be asking for
            // WS-Security on top): the ladder reads it.
            return if second.www_authenticate.is_empty() { Ok(second) } else { Err(SourceError::Auth) };
        }
        *self.lock() = Some(client);
        Ok(second)
    }

    /// The `Authorization` of the kept challenge for this request, if any.
    fn authorize(&self, target: &str, envelope: &[u8]) -> Result<Option<HeaderValue>, SourceError> {
        let Some(creds) = &self.creds else { return Ok(None) };
        let mut guard = self.lock();
        let Some(client) = guard.as_mut() else { return Ok(None) };
        respond(client, creds, target, envelope).map(Some)
    }
}

/// The client for the challenges of a `401`: Digest when offered, else
/// Basic; `None` when there is nothing this client can answer.
fn challenge(headers: &[String]) -> Option<PasswordClient> {
    let mut builder = PasswordClient::builder();
    for value in headers {
        builder = builder.challenges(value);
    }
    builder.build().ok()
}

fn respond(
    client: &mut PasswordClient,
    creds: &Credentials,
    target: &str,
    body: &[u8],
) -> Result<HeaderValue, SourceError> {
    let params = PasswordParams {
        username: creds.user(),
        password: creds.password(),
        uri: target,
        method: "POST",
        body: Some(body),
    };
    let answer = client
        .respond(&params)
        .map_err(|_| SourceError::Protocol("an HTTP challenge this client cannot answer".into()))?;
    let mut value = HeaderValue::from_str(&answer)
        .map_err(|_| SourceError::Protocol("an HTTP answer that is not a header".into()))?;
    value.set_sensitive(true);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_print_redacted() {
        let text = format!("{:?}", Credentials::new("admin", "hunter2"));
        assert!(!text.contains("admin") && !text.contains("hunter2"), "{text}");
    }

    #[test]
    fn a_challenge_nobody_here_answers_builds_no_client() {
        assert!(challenge(&["WSSE realm=\"x\"".to_owned()]).is_none());
        assert!(challenge(&[]).is_none());
        assert!(challenge(&["Basic realm=\"cam\"".to_owned()]).is_some());
    }

    #[test]
    fn digest_is_preferred_over_basic_when_both_are_offered() {
        let mut client = challenge(&[
            "Basic realm=\"cam\"".to_owned(),
            "Digest realm=\"cam\", nonce=\"abc\", qop=\"auth\"".to_owned(),
        ])
        .unwrap();
        let creds = Credentials::new("u", "p");
        let value = respond(&mut client, &creds, "/onvif/device_service", b"<x/>").unwrap();
        assert!(value.to_str().unwrap().starts_with("Digest "), "{value:?}");
        assert!(value.is_sensitive());
    }
}
