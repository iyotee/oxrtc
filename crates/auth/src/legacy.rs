//! The keys that existed before `auth:` are users, and this is where they
//! become users: `api.username` and `api.password`, `api.token`,
//! `rtsp.username` and `rtsp.password`, `rtsp.local_auth: false`.
//!
//! A lane that adds a key of the same kind (`rtmp.username`, `moq.token`,
//! `srt.passphrase`...) builds its user here with [`implicit_user`] and writes
//! no checker of its own: one decision engine, one place where a credential is
//! compared.
//!
//! The old keys held a password as it was typed, whatever it looked like: the
//! text is read as a `plain:` literal, so a legacy password that starts with
//! `sha256:` stays a password and does not turn into a hash.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use oxrtc_core::auth::{Action, IpNets, Protocol};

use crate::credential::{Options, Secret, SecretError};
use crate::pattern::RegexBudget;
use crate::permission::{Permission, PermissionSpec, Rules};
use crate::user::{ANY, Credential, Origin, User};

/// The protocols the API's listener carries: the API itself and what it
/// serves.
pub const API_PROTOCOLS: [Protocol; 3] = [Protocol::Http, Protocol::Hls, Protocol::Webrtc];

/// The name of the user `api.token` stands for.
pub const TOKEN_USER: &str = "token";

/// How a legacy user proves itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proof<'a> {
    /// Nothing (`rtsp.local_auth: false`).
    Nothing,
    /// A user name's password.
    Password(&'a str),
    /// A token.
    Token(&'a str),
}

/// A user the legacy keys stand for: `grants` are the actions it may do and
/// the protocols it may do them through (an empty list: all of them), on
/// every stream.
pub fn implicit_user(
    name: &str,
    proof: Proof<'_>,
    networks: IpNets,
    grants: &[(Action, &[Protocol])],
) -> Result<User, SecretError> {
    let literal = |text: &str| Secret::parse_text(&format!("plain:{text}"), &Options::default()).map(Arc::new);
    let credential = match &proof {
        Proof::Nothing => Credential::None,
        Proof::Password(password) => Credential::Password(literal(password)?),
        Proof::Token(token) => Credential::Token(literal(token)?),
    };
    let mut budget = RegexBudget::new();
    let permissions = grants
        .iter()
        .filter_map(|(action, protocols)| {
            let spec = PermissionSpec {
                action: action.as_str().to_owned(),
                protocols: protocols.iter().map(|p| p.as_str().to_owned()).collect(),
                ..PermissionSpec::default()
            };
            // A spec made from the enums' own names cannot be refused.
            Permission::build(&spec, &mut budget).ok()
        })
        .collect();
    let mut hasher = DefaultHasher::new();
    (name, format!("{proof:?}"), networks.as_slice().len()).hash(&mut hasher);
    for net in networks.as_slice() {
        net.hash(&mut hasher);
    }
    for (action, protocols) in grants {
        (*action as u8, protocols.iter().map(|p| *p as u8).collect::<Vec<_>>()).hash(&mut hasher);
    }
    Ok(User::from_parts(name, credential, networks, Rules::new(permissions), false, hasher.finish(), Origin::Legacy))
}

/// `api.username` + `api.password`: every action, through the protocols the
/// API carries.
pub fn api_password(user: &str, password: &str) -> Result<User, SecretError> {
    implicit_user(user, Proof::Password(password), IpNets::default(), &every_action(&API_PROTOCOLS))
}

/// `api.token`: a user named `token`, the same scope.
pub fn api_token(token: &str) -> Result<User, SecretError> {
    implicit_user(TOKEN_USER, Proof::Token(token), IpNets::default(), &every_action(&API_PROTOCOLS))
}

/// `rtsp.username` + `rtsp.password`: reading and playing back over RTSP.
pub fn rtsp_password(user: &str, password: &str) -> Result<User, SecretError> {
    implicit_user(user, Proof::Password(password), IpNets::default(), &RTSP_READ)
}

/// `rtsp.local_auth: false`: anyone on this machine reads over RTSP (go2rtc's
/// rule for its loopback).
pub fn rtsp_local() -> Result<User, SecretError> {
    let loopback = IpNets::parse(["127.0.0.0/8", "::1"]).unwrap_or_default();
    implicit_user(ANY, Proof::Nothing, loopback, &[(Action::Read, &[Protocol::Rtsp])])
}

/// `api.allow_unauthenticated: true` with nothing else: everyone, every
/// action, through the API's protocols (the warning at start-up stays).
pub fn api_open() -> Result<User, SecretError> {
    implicit_user(ANY, Proof::Nothing, IpNets::default(), &every_action(&API_PROTOCOLS))
}

const RTSP_READ: [(Action, &[Protocol]); 2] =
    [(Action::Read, &[Protocol::Rtsp]), (Action::Playback, &[Protocol::Rtsp])];

fn every_action(protocols: &'static [Protocol]) -> Vec<(Action, &'static [Protocol])> {
    Action::ALL.iter().map(|action| (*action, protocols)).collect()
}

#[cfg(test)]
#[path = "legacy_tests.rs"]
mod tests;
