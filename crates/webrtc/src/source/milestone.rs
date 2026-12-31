//! Milestone XProtect as a source (F29 WH3): `webrtc:https://host/api#format=
//! milestone#username=#password=#cameraId=[#streamId=][#playbackTime=
//! #skipGaps #speed=]`, go2rtc's `milestoneClient` for live and playback in
//! one dialect, and better where that one is silent.
//!
//! **The server offers.** The exchange, in order ([`super::milestone_wire`]
//! has the documents):
//!
//! 1. a login, `POST /IDP/connect/token`, for a bearer that lives
//!    `expires_in` seconds (bounded; it is renewed before it ends and given to
//!    the session, which would die with it);
//! 2. `POST /REST/v1/WebRTC/Session` with the camera, the stream and the
//!    playback node, answered with the session id and the server's offer;
//! 3. the engine **answers** that offer ([`oxrtc_core::PeerSession::accept_offer`]:
//!    this side is the DTLS client), the candidates gathered within the
//!    source's bound are written into the answer, and `PATCH /Session/<id>`
//!    gives it to the gateway;
//! 4. candidates are exchanged through `/IceCandidates/<id>` for the handshake's
//!    bound, where the gateway has that endpoint (go2rtc leaves it unused);
//! 5. the session is ended with a `DELETE` where the gateway takes one.
//!
//! A `401` is answered with one new login. The user, the password and the
//! tokens are never in a message, a log or a listing.

use std::sync::{Arc, Mutex, PoisonError};

use oxrtc_core::{BoxFuture, MediaKind, PeerConnector, PeerError, Secret, SourceSpec, SpecError};
use url::Url;

use super::dialect::{Dialect, DialectRequest, DialectSession, Signalled};
use super::http::{Http, decoded};
use super::milestone_api::{Api, Verb};
use super::milestone_session::{Remote, Unfinished, exchange_candidates, keep_token};
use super::milestone_wire::{
    MAX_SESSION_BYTES, MAX_TOKEN_BYTES, Playback, SESSION_PATH, SessionRequest, answer_patch, first_mid, is_iso_time,
    parse_session,
};
use super::spec::PullOptions;
use super::whep::complete;
use super::whep_wire::refusal;

/// The fragments a Milestone source reads besides the common ones.
pub const FRAGMENTS: [&str; 8] =
    ["username", "password", "cameraId", "streamId", "playbackTime", "skipGaps", "speed", "redirect"];
/// The longest user name or password, in bytes.
pub const MAX_CREDENTIAL_BYTES: usize = 256;
/// The longest camera or stream id, in bytes.
pub const MAX_ID_BYTES: usize = 128;
/// The fastest playback XProtect accepts (`0 < speed <= 32`).
pub const MAX_SPEED: f64 = 32.0;

/// XProtect's WebRTC gateway.
pub struct Milestone;

/// What a source's fragments say, read once.
struct Settings {
    username: String,
    password: Secret,
    request: SessionRequest,
}

fn invalid(reason: impl Into<String>) -> SpecError {
    SpecError::Invalid(reason.into())
}

fn once<'a>(spec: &'a SourceSpec, key: &'a str) -> Result<Option<&'a str>, SpecError> {
    let mut values = spec.fragment_all(key);
    let first = values.next();
    if values.next().is_some() {
        return Err(invalid(format!("#{key} is given once")));
    }
    Ok(first)
}

fn credential(spec: &SourceSpec, key: &str) -> Result<String, SpecError> {
    // A `#` or a space is written `%23` and `%20` in a fragment's value.
    let text = once(spec, key)?.map(decoded).filter(|t| !t.is_empty());
    match text {
        Some(t) if t.len() <= MAX_CREDENTIAL_BYTES && !t.chars().any(char::is_control) => Ok(t),
        Some(_) => Err(invalid(format!("#{key} is at most {MAX_CREDENTIAL_BYTES} bytes with no control character"))),
        None => Err(invalid(format!("a milestone source needs #{key}: XProtect logs in with a user and a password"))),
    }
}

fn id_of(spec: &SourceSpec, key: &str, required: bool) -> Result<Option<String>, SpecError> {
    match once(spec, key)? {
        Some(id) if !id.is_empty() && id.len() <= MAX_ID_BYTES && id.bytes().all(|b| matches!(b, 0x21..=0x7E)) => {
            Ok(Some(id.to_owned()))
        }
        Some(_) => Err(invalid(format!("#{key} is printable ASCII with no space, at most {MAX_ID_BYTES} bytes"))),
        None if required => Err(invalid(format!("a milestone source needs #{key}: the camera's id"))),
        None => Ok(None),
    }
}

fn settings_of(options: &PullOptions) -> Result<Settings, SpecError> {
    let spec = options.spec();
    match spec.fragment("redirect") {
        None | Some("same") => {}
        // go2rtc's client follows anywhere and sends the body again, password included.
        Some("any") => {
            return Err(invalid(
                "a milestone source takes no #redirect=any: every request carries a password or a token in its body",
            ));
        }
        Some(_) => return Err(invalid("#redirect is same")),
    }
    if options.token.is_some() || options.headers.iter().any(|h| h.name.eq_ignore_ascii_case("authorization")) {
        return Err(invalid(
            "a milestone source logs in with #username and #password: #token and an Authorization #header are refused",
        ));
    }
    if Url::parse(spec.target()).is_ok_and(|u| !u.username().is_empty() || u.password().is_some()) {
        return Err(invalid(
            "give the user and the password of a milestone source as #username= and #password=, not in the address",
        ));
    }
    if !options.media.allows(MediaKind::Video) {
        return Err(invalid("a milestone source is pulled for its video: #media=audio leaves none"));
    }
    let (username, password) = (credential(spec, "username")?, credential(spec, "password")?);
    let camera_id = id_of(spec, "cameraId", true)?.unwrap_or_default();
    let stream_id = id_of(spec, "streamId", false)?;
    let time = once(spec, "playbackTime")?;
    let skip_gaps = spec.flag("skipGaps");
    let speed = match once(spec, "speed")? {
        None => None,
        Some(raw) => match raw.parse::<f64>() {
            Ok(speed) if speed.is_finite() && speed > 0.0 && speed <= MAX_SPEED => Some(speed),
            _ => return Err(invalid(format!("#speed is a number above 0 and at most {MAX_SPEED}"))),
        },
    };
    let playback = match time {
        Some(time) if is_iso_time(time) => Some(Playback { time: time.to_owned(), skip_gaps, speed }),
        Some(_) => {
            return Err(invalid("#playbackTime is an ISO 8601 date and time with a zone, as 2024-02-29T10:15:00Z"));
        }
        None if skip_gaps || speed.is_some() => {
            return Err(invalid("#skipGaps and #speed apply to a recording: give #playbackTime"));
        }
        None => None,
    };
    Ok(Settings {
        username,
        password: Secret::new(password),
        request: SessionRequest {
            camera_id,
            stream_id,
            playback,
            include_audio: options.media.allows(MediaKind::Audio),
        },
    })
}

impl Dialect for Milestone {
    fn name(&self) -> &'static str {
        "milestone"
    }

    fn fragments(&self) -> &'static [&'static str] {
        &FRAGMENTS
    }

    fn validate(&self, options: &PullOptions) -> Result<(), SpecError> {
        settings_of(options).map(|_| ())
    }

    fn connect(
        &self,
        request: DialectRequest,
        connector: Arc<dyn PeerConnector>,
    ) -> BoxFuture<'static, Result<Arc<dyn DialectSession>, PeerError>> {
        Box::pin(establish(request, connector))
    }
}

async fn establish(
    request: DialectRequest,
    connector: Arc<dyn PeerConnector>,
) -> Result<Arc<dyn DialectSession>, PeerError> {
    let DialectRequest { url, options, config, sink, cancel } = request;
    let settings = settings_of(&options).map_err(|e| PeerError::Unsupported(e.to_string()))?;
    let (handshake, gather) = (config.timeouts.handshake, config.timeouts.stun_gather);
    let (login, base) = Http::new(&options, &url, MAX_TOKEN_BYTES, handshake)?;
    let (http, _) = Http::new(&options, &url, MAX_SESSION_BYTES, handshake)?;
    let api = Arc::new(Api::new(login, http, &base, settings.username.clone(), settings.password.clone()));
    api.renew().await?;
    let created =
        api.call(Verb::Post, SESSION_PATH, Some(&settings.request.body(&options.ice_servers)), "the session").await?;
    if created.status != 200 && created.status != 201 {
        return Err(refusal(created.status, "the session"));
    }
    let opened = parse_session(&created.body)?;
    let mut unfinished = Unfinished(Some(Arc::new(Remote { api: api.clone(), id: opened.id.clone() })));
    let remote = unfinished.0.clone().ok_or_else(|| PeerError::Protocol("the session vanished".to_owned()))?;
    let peer = connector.open(config, sink, cancel.child_token())?;
    let answered = async {
        let answer = peer.accept_offer(&opened.offer).await?;
        let mut candidates = peer.local_candidates();
        let answer = complete(answer, &mut candidates, gather).await;
        let patched =
            api.call(Verb::Patch, &Api::session_path(&opened.id), Some(&answer_patch(&answer)), "the answer").await?;
        if patched.status / 100 != 2 {
            return Err(refusal(patched.status, "the answer"));
        }
        Ok((answer, candidates))
    }
    .await;
    let (answer, candidates) = match answered {
        Ok(done) => done,
        Err(error) => {
            unfinished.delete_now().await;
            return Err(error);
        }
    };
    unfinished.finish();
    let stop = cancel.child_token();
    let ended = Mutex::new(Some(stop.clone()));
    let closing = remote.clone();
    let session: Arc<dyn DialectSession> = Arc::new(Signalled::new(peer, async move {
        if let Some(stop) = ended.lock().unwrap_or_else(PoisonError::into_inner).take() {
            stop.cancel();
        }
        closing.delete().await;
    }));
    tokio::spawn(keep_token(remote.clone(), stop.clone()));
    let mid = first_mid(&answer).to_owned();
    tokio::spawn(exchange_candidates(remote, Arc::downgrade(&session), candidates, answer, mid, handshake, stop));
    Ok(session)
}

#[cfg(test)]
#[path = "milestone_tests.rs"]
mod tests;
