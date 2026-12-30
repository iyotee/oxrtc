//! MediaMTX's `runOn*` command lines as web hooks.
//!
//! MediaMTX 1.21.3 runs `curl http://...` on an event; oxrtc never runs a
//! program, so a `curl` or `wget` line that only makes one request is
//! translated into the endpoint that sends it ([`translate_command`]), and
//! everything else is refused with the reason. The line is read as MediaMTX
//! reads it ([`crate::split`]); its `$MTX_*` variables stay as the template
//! spellings of [`crate::template`]. A reason never holds an argument: a
//! command line holds tokens.
//!
//! Used by `hooks.streams.<name>.on_*` ([`crate::sugar`]) and offered to a
//! configuration importer.

use crate::config::{Endpoint, RawEndpoint};
use crate::curl_line::{self, Refused, Request};
use crate::kind::EventKind;
use crate::mediamtx::Scope;
use crate::sugar;

/// The longest command line read, in bytes.
pub const MAX_COMMAND_BYTES: usize = 4096;

/// The web hook a command line is.
#[derive(Clone)]
pub struct Rule {
    /// The event it is sent on.
    pub kind: EventKind,
    /// Whether MediaMTX reads the key per path or once for the server.
    pub scope: Scope,
    /// The endpoint: `events` is set, `streams` is the caller's.
    pub endpoint: RawEndpoint,
    /// What differs from the command, for the operator.
    pub notes: Vec<String>,
}

/// Never prints the request: an address and a header hold tokens.
impl std::fmt::Debug for Rule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Rule({}, {} notes)", self.kind.name(), self.notes.len())
    }
}

/// What one `runOn*` key and its value become.
#[derive(Debug, Clone)]
pub enum Translated {
    /// A web hook.
    Hook(Box<Rule>),
    /// The value is a gate's setting of this name (a duration as written).
    Setting(&'static str),
    /// Nothing to carry over, and why.
    Dropped(&'static str),
    /// Not expressible as a web hook, and why.
    Unsupported(String),
}

/// What to write instead of a command.
const INSTEAD: &str = "command hooks are not built, no program is ever run; write the http:// or https:// address of \
                       a web hook, or a curl or wget line that only calls one (docs/HOOKS.md)";

/// The word of a command shown in a message: short, and nothing that could be
/// part of an address or a credential.
pub(crate) fn shown_word(value: &str) -> Option<&str> {
    let word = value.split_whitespace().next()?;
    (word.len() <= 24 && word.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
        .then_some(word)
}

fn unsupported(value: &str, why: &str) -> Translated {
    let word = shown_word(value).map_or(String::new(), |w| format!(" (first word: {w})"));
    Translated::Unsupported(format!("a command{word} is not a web hook: {why}{INSTEAD}"))
}

/// Translates one MediaMTX key (`runOnRead`, or `on_read`) and its value.
#[must_use]
pub fn translate_command(key: &str, value: &str) -> Translated {
    match key {
        "runOnDemandStartTimeout" => return Translated::Setting("start_timeout_ms"),
        "runOnDemandCloseAfter" => return Translated::Setting("close_after_ms"),
        _ => {}
    }
    if key.strip_suffix("Restart").is_some_and(sugar::is_hook_key) {
        return Translated::Dropped("a web request has no process to restart; a delivery that fails is retried");
    }
    let Some(row) = sugar::row_of(key) else {
        return Translated::Unsupported("not a hook (docs/HOOKS.md lists them)".to_owned());
    };
    if value.len() > MAX_COMMAND_BYTES {
        return Translated::Unsupported(format!("a command of more than {MAX_COMMAND_BYTES} bytes"));
    }
    if value.contains('\0') {
        return Translated::Unsupported("a command holding a NUL byte".to_owned());
    }
    let demand = matches!(row.hook, "runOnDemand" | "runOnUnDemand");
    let request = match curl_line::read(value) {
        Ok(Some(request)) => request,
        Ok(None) => return Translated::Dropped("no command is written"),
        Err(Refused::Program) if demand => {
            return unsupported(value, "a command that starts a source is a gate hook or an ffmpeg: source; ");
        }
        Err(Refused::Program) => return unsupported(value, ""),
        Err(Refused::Because(why)) => return unsupported(value, &format!("{why}; ")),
    };
    let Request { mut endpoint, mut notes } = request;
    endpoint.events = Some(vec![row.kind.name().to_owned()]);
    if demand {
        notes.push("a notification: it tells of the demand and does not start a source".to_owned());
    }
    // The same checks a written endpoint passes, so that a rule always loads.
    if let Err(error) = Endpoint::build("translated", endpoint.clone()) {
        return unsupported(value, &format!("{}: {}; ", error.key, error.reason));
    }
    Translated::Hook(Box::new(Rule { kind: row.kind, scope: row.scope, endpoint, notes }))
}

#[cfg(test)]
#[path = "translate_tests.rs"]
mod tests;
