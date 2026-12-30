//! The listener kit (F20P3, feature `testkit`): one set of principals and one
//! decision table that every protocol of oxrtc has to reproduce. A listener's
//! tests implement [`Probe`] (one attempt, on the wire of that protocol) and
//! call [`run`]; `apps/oxrtc/tests/auth_matrix.rs` does it for the listeners
//! that exist, and `tests/golden/mediamtx_matrix.json` holds the same table
//! against MediaMTX. Never part of a build of the server.
//!
//! The table is written by hand from the permissions of [`FIXTURE`], never
//! computed by the engine: a fault of the engine must show as a difference.

use std::future::Future;

use oxrtc_core::auth::{Action, Denied, DenyKind, Grant, Protocol};

use crate::assemble;
use crate::engine::Engine;
use crate::verify::Verifier;

/// The users of the internal method. Two more principals of the table,
/// [`Who::Jwt`] and [`Who::Backend`], are not in a user list: they belong to
/// the `jwt` and `http` methods ([`Who::method`]).
pub const FIXTURE: &str = "
auth:
  users:
    - {user: viewer, pass: viewer-pw, permissions: [{action: read, path: cam1}]}
    - {user: operator, pass: operator-pw, permissions: [{action: read, path: 'cam*'}, {action: streams, path: 'cam*'}]}
    - {user: publisher, pass: publisher-pw, permissions: [{action: publish, path: cam1}]}
    - {user: admin, pass: admin-pw, permissions: [{action: api}, {action: read}, {action: playback}, {action: publish, path: cam2}]}
    - user: elsewhere
      pass: elsewhere-pw
      ips: [192.0.2.0/24]
      permissions: [{action: api}, {action: read}, {action: publish}, {action: playback}]
";

/// Who asks: the seven principals of the plan, and the three ways of being
/// nobody.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Who {
    /// No credential at all.
    Nobody,
    /// Reads `cam1`.
    Viewer,
    /// Reads and changes the streams `cam*`.
    Operator,
    /// Publishes to `cam1`.
    Publisher,
    /// `api`, reads and plays back everything, publishes to `cam2`.
    Admin,
    /// Everything, from 192.0.2.0/24 only: refused from any other address.
    Elsewhere,
    /// A token whose claim lets it read `cam1`.
    Jwt,
    /// A name the HTTP backend lets read `cam2`.
    Backend,
    /// [`Who::Viewer`]'s name with another password.
    WrongPassword,
    /// A name no user has.
    UnknownUser,
}

impl Who {
    /// Every row of the table.
    pub const ALL: [Who; 10] = [
        Who::Nobody,
        Who::Viewer,
        Who::Operator,
        Who::Publisher,
        Who::Admin,
        Who::Elsewhere,
        Who::Jwt,
        Who::Backend,
        Who::WrongPassword,
        Who::UnknownUser,
    ];

    /// The user name and password it sends; `None` sends nothing, or
    /// ([`Who::method`]) something only another method can make.
    pub const fn password(self) -> Option<(&'static str, &'static str)> {
        match self {
            Who::Nobody | Who::Jwt | Who::Backend => None,
            Who::Viewer => Some(("viewer", "viewer-pw")),
            Who::Operator => Some(("operator", "operator-pw")),
            Who::Publisher => Some(("publisher", "publisher-pw")),
            Who::Admin => Some(("admin", "admin-pw")),
            Who::Elsewhere => Some(("elsewhere", "elsewhere-pw")),
            Who::WrongPassword => Some(("viewer", "not-the-password")),
            Who::UnknownUser => Some(("ghost", "viewer-pw")),
        }
    }

    /// The method that is needed to check it and that [`engine`] is not.
    pub const fn method(self) -> Option<&'static str> {
        match self {
            Who::Jwt => Some("jwt"),
            Who::Backend => Some("http"),
            _ => None,
        }
    }

    /// What it may do, from a loopback address: every other target is refused.
    pub const fn allowed(self) -> &'static [(Action, &'static str)] {
        use Action::{Api, Playback, Publish, Read, Streams, Talk};
        match self {
            Who::Viewer | Who::Jwt => &[(Read, "cam1")],
            Who::Backend => &[(Read, "cam2")],
            Who::Operator => &[(Read, "cam1"), (Read, "cam2"), (Streams, "cam1")],
            Who::Publisher => &[(Publish, "cam1")],
            Who::Admin => &[
                (Read, "cam1"),
                (Read, "cam2"),
                (Read, "lobby"),
                (Publish, "cam2"),
                (Playback, "cam1"),
                (Streams, "cam1"),
                (Streams, "lobby"),
                (Talk, "cam1"),
                (Api, ""),
            ],
            Who::Nobody | Who::Elsewhere | Who::WrongPassword | Who::UnknownUser => &[],
        }
    }

    /// The row of the table: what an attempt of `action` on `name` must give.
    pub fn expected(self, action: Action, name: &str) -> Outcome {
        if self == Who::Nobody {
            Outcome::Challenged
        } else if self.allowed().contains(&(action, name)) {
            Outcome::Allowed
        } else {
            Outcome::Refused
        }
    }
}

/// What is attempted: every action on the names that tell the rules apart
/// (`cam1`; `cam2`, matched by `cam*` only; `lobby`, matched by neither).
pub const TARGETS: [(Action, &str); 10] = [
    (Action::Read, "cam1"),
    (Action::Read, "cam2"),
    (Action::Read, "lobby"),
    (Action::Publish, "cam1"),
    (Action::Publish, "cam2"),
    (Action::Playback, "cam1"),
    (Action::Streams, "cam1"),
    (Action::Streams, "lobby"),
    (Action::Talk, "cam1"),
    (Action::Api, ""),
];

/// What a listener did with an attempt, as its protocol shows it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// Past authentication, whatever the answer to the request itself.
    Allowed,
    /// Nothing was sent and one could pass: asked for a credential.
    Challenged,
    /// The credential was refused.
    Refused,
    /// The address is banned.
    Banned,
    /// The connection was closed without an answer, or nothing could be said.
    Closed,
}

impl Outcome {
    /// The outcome of a listener that asks the engine directly.
    pub fn of(answer: &Result<Grant, Denied>) -> Outcome {
        match answer {
            Ok(_) => Outcome::Allowed,
            Err(denied) if denied.ask_credentials => Outcome::Challenged,
            Err(denied) => match denied.kind {
                DenyKind::Credentials | DenyKind::Expired => Outcome::Refused,
                DenyKind::Banned => Outcome::Banned,
                DenyKind::Unavailable => Outcome::Closed,
            },
        }
    }
}

/// One protocol's way of attempting an action.
pub trait Probe {
    /// The protocol, as the permissions name it.
    fn protocol(&self) -> Protocol;

    /// Whether the protocol has a message for this action.
    fn carries(&self, action: Action) -> bool;

    /// Sends `who`'s credential with the message of `action` on `name`, from a
    /// loopback address.
    fn attempt(&mut self, who: Who, action: Action, name: &str) -> impl Future<Output = Outcome> + Send;
}

/// What a probe's run found.
#[derive(Debug, Default)]
pub struct Report {
    /// Attempts made.
    pub asked: usize,
    /// Attempts that did not give the table's outcome, one line each.
    pub wrong: Vec<String>,
}

/// Every principal the internal method can check, on every target the probe
/// carries.
pub async fn run<P: Probe + Send>(probe: &mut P) -> Report {
    let mut report = Report::default();
    let targets: Vec<_> = TARGETS.into_iter().filter(|(action, _)| probe.carries(*action)).collect();
    for who in Who::ALL.into_iter().filter(|who| who.method().is_none()) {
        for &(action, name) in &targets {
            let got = probe.attempt(who, action, name).await;
            let wanted = who.expected(action, name);
            report.asked += 1;
            if got != wanted {
                let protocol = probe.protocol().as_str();
                report.wrong.push(format!(
                    "{protocol}: {who:?} {} {name}: {got:?}, the table says {wanted:?}",
                    action.as_str()
                ));
            }
        }
    }
    report
}

/// The engine of [`FIXTURE`].
///
/// # Errors
///
/// The fixture does not assemble: the text of the refusal.
pub fn engine() -> Result<Engine, String> {
    let built = assemble::from_text(FIXTURE, None).map_err(|error| error.to_string())?;
    Ok(Engine::new(built.users, Verifier::standard(), crate::Options::default()))
}

#[cfg(test)]
#[path = "testkit_tests.rs"]
mod tests;
