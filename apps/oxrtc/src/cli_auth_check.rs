//! `oxrtc auth check`: the dry run of the permission model (F20A3). It builds
//! the engine the listeners use from the configuration file and asks it one
//! question, so an operator sees what a request would get before a client
//! does. It prints the verdict and the rule that matched, never a secret.

use std::io::BufRead;
use std::net::IpAddr;
use std::path::PathBuf;

use oxrtc_auth::assemble;
use oxrtc_auth::credential::Options;
use oxrtc_auth::engine::{Engine, Explanation};
use oxrtc_auth::verify::Verifier;
use oxrtc_core::auth::{Action, AuthRequest, Credentials, DenyKind, Protocol};

use crate::cli::{CliError, flag_name};
use crate::cli_auth::{AuthCommand, AuthError};
use crate::cli_auth_backend;

/// The question: which file, who, what, where from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckArgs {
    /// `-c`: the configuration file.
    pub config: PathBuf,
    /// `--user`: the name the request carries; none is a request without credentials.
    pub user: Option<String>,
    /// `--password-stdin`: the password is one line of standard input.
    pub password_stdin: bool,
    /// `--action`.
    pub action: Action,
    /// `--path`: the stream name (`""` for an action that names none).
    pub path: String,
    /// `--ip`: the client's address.
    pub ip: IpAddr,
    /// `--protocol`.
    pub protocol: Protocol,
    /// `--query`: the raw query string the request carries (an HTTP backend is sent it).
    pub query: String,
    /// `--user-agent`: the client's `User-Agent` (an HTTP backend is sent it).
    pub user_agent: String,
}

/// Reads what follows `auth check`.
pub fn parse<I: Iterator<Item = String>>(mut args: I) -> Result<AuthCommand, CliError> {
    let (mut config, mut user, mut action, mut path, mut ip, mut protocol) =
        (None, None, None, String::new(), None, None);
    let (mut query, mut user_agent) = (String::new(), String::new());
    let mut password_stdin = false;
    let mut seen: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        // a word that is no flag may be a password typed where it must not be: it is never quoted
        let Some(name) = flag_name(&arg) else { return Err(CliError::AuthNoWord) };
        let name = name.to_owned();
        if name == "password-stdin" {
            password_stdin = true;
            continue;
        }
        if !matches!(name.as_str(), "c" | "user" | "action" | "path" | "ip" | "protocol" | "query" | "user-agent") {
            return Err(CliError::Unknown(format!("--{}", name.split('=').next().unwrap_or_default())));
        }
        if seen.contains(&name) {
            return Err(CliError::FlagTwice(arg));
        }
        let value = args.next().ok_or_else(|| CliError::MissingValue(arg.clone()))?;
        let bad = || CliError::BadChoice(arg.clone());
        match name.as_str() {
            "c" => config = Some(PathBuf::from(value)),
            "user" => user = Some(value),
            "action" => action = Some(Action::parse(&value).ok_or_else(bad)?),
            "path" => path = value,
            "query" => query = value,
            "user-agent" => user_agent = value,
            "ip" => ip = Some(value.parse::<IpAddr>().map_err(|_| bad())?),
            _ => protocol = Some(Protocol::parse(&value).ok_or_else(bad)?),
        }
        seen.push(name);
    }
    let missing = CliError::AuthCheckNeeds;
    Ok(AuthCommand::Check(CheckArgs {
        config: config.ok_or(missing("-c FILE"))?,
        user,
        password_stdin,
        action: action.ok_or(missing("--action"))?,
        path,
        ip: ip.ok_or(missing("--ip"))?,
        protocol: protocol.ok_or(missing("--protocol"))?,
        query,
        user_agent,
    }))
}

/// Runs the check: the verdict line, and whether the request is let through.
pub fn run(args: &CheckArgs, stdin: &mut dyn BufRead) -> Result<(bool, String), AuthError> {
    let text = std::fs::read_to_string(&args.config)
        .map_err(|_| AuthError::Check("the configuration file cannot be read".into()))?;
    let base = args.config.parent().map(PathBuf::from);
    let built = assemble::from_text(&text, base.clone()).map_err(|error| AuthError::Check(error.to_string()))?;
    let password = if args.password_stdin {
        let mut line = String::new();
        stdin.read_line(&mut line)?;
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            return Err(AuthError::NoPassword);
        }
        Some(line.to_owned())
    } else {
        None
    };
    let credentials = match (&args.user, password) {
        (Some(user), Some(pass)) => Credentials::Password { user: user.clone(), pass },
        (Some(_), None) => return Err(AuthError::Check("--user needs --password-stdin".into())),
        (None, Some(token)) => Credentials::Token(token),
        (None, None) => Credentials::None,
    };
    let mut request = AuthRequest::new(args.action, &args.path, args.protocol, args.ip).with_credentials(credentials);
    request.query = &args.query;
    request.user_agent = &args.user_agent;
    let section = assemble::section_from_text(&text).map_err(|error| AuthError::Check(error.to_string()))?;
    if let Some(section) = section
        && let Some(verdict) = cli_auth_backend::check(&section, &request)?
    {
        return Ok(verdict);
    }
    let options = Options { base_dir: base, ..Options::default() };
    let engine = Engine::new(built.users, Verifier::standard(), options);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build()?;
    let explanation = runtime.block_on(engine.explain(&request));
    Ok(match explanation {
        Explanation::Allowed(decision) => (
            true,
            format!("allow: user {} permission {} (counting roles first, from 0)", decision.user, decision.permission),
        ),
        Explanation::Denied { kind: DenyKind::Credentials, ask_credentials: true } => {
            (false, "deny: no credential was given and one could make this pass: the listener asks for it".into())
        }
        Explanation::Denied { kind: DenyKind::Unavailable, .. } => (false, "deny: the hashing gate was busy".into()),
        Explanation::Denied { .. } => {
            (false, "deny: no user fits (address, permission and credential, all three)".into())
        }
    })
}

#[cfg(test)]
#[path = "cli_auth_check_tests.rs"]
mod tests;
