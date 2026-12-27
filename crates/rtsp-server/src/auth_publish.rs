//! Who may publish by name (F13P2, D182): the side of the gate that answers an
//! `ANNOUNCE` on `rtsp://host/<stream>`.
//!
//! The credential of a publisher is not the one of a reader: it is the ingest's
//! (`rtsp.publish_username`, else `rtsp.username`), judged by the
//! [`oxrtc_core::Authorizer`] the ingest holds. A publisher is never asked for
//! the credential of a reader it was not given, and a reader never passes with
//! the one of a publisher: the two are told apart by the request's method and by
//! what the connection already holds.

use oxrtc_core::{Action, Credentials};
use rtsp_types::Method;
use rtsp_types::headers::AUTHORIZATION;

use crate::Shared;
use crate::auth::{Gate, MAX_AUTHORIZATION_LEN, Outcome};
use crate::conn::Req;
use crate::recorder_named::Rejected;

/// Whose credential a request needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// A reader's (`rtsp.username`).
    Read,
    /// A publisher's, checked by the `ANNOUNCE`'s own handling or by what the
    /// connection already proved: the gate asks nothing.
    Publish,
    /// Either: a request that comes before the client says which it is.
    Either,
}

/// The scope of `request`. `recording`: the connection holds a publication
/// that its `ANNOUNCE` authenticated.
pub(crate) fn scope_of(shared: &Shared, request: &Req, recording: bool) -> Scope {
    if shared.ingest.is_none() {
        return Scope::Read;
    }
    match request.method() {
        Method::Announce => Scope::Publish,
        // The one request a client sends before it has said what it is.
        Method::Options => Scope::Either,
        Method::Setup | Method::Record | Method::Teardown | Method::GetParameter | Method::SetParameter
            if recording =>
        {
            Scope::Publish
        }
        _ => Scope::Read,
    }
}

/// The secret of `user` as a publisher, for a Digest or Basic check.
pub(crate) fn publish_secret(shared: &Shared, user: &str) -> Option<String> {
    let ingest = shared.ingest.as_ref()?;
    ingest.authorizer().secret(Action::Publish, user).map(|secret| secret.expose().to_owned())
}

impl Gate {
    /// What a publisher's `ANNOUNCE` proved: `Ok(None)` when it sent no
    /// credential (the authorizer says whether none will do), the user and the
    /// secret it proved it knows, or the answer to give: a challenge for a
    /// nonce this connection did not issue, a refusal for anything wrong.
    pub(crate) fn publisher(&mut self, shared: &Shared, request: &Req) -> Result<Option<Credentials>, Rejected> {
        let Some(value) = request.header(&AUTHORIZATION).map(|v| v.as_str().trim()) else { return Ok(None) };
        if value.len() > MAX_AUTHORIZATION_LEN {
            return Err(Rejected::Refuse(self.challenge(request, false)));
        }
        let lookup = |user: &str| publish_secret(shared, user);
        match self.verify(request, value, &lookup) {
            Outcome::Right(proven) => Ok(Some(Credentials::new(proven.user, proven.secret))),
            Outcome::OldNonce => Err(Rejected::Answer(self.challenge(request, true))),
            Outcome::Wrong => Err(Rejected::Refuse(self.challenge(request, false))),
        }
    }
}
