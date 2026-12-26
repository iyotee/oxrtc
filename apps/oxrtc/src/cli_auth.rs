//! `oxrtc auth hash`: makes the `pass:` line to paste into the configuration
//! (F20A2). The password is read from the terminal twice without echo, or once
//! from standard input when it is not a terminal (a pipe, a script): never
//! from an argument, which a process list and a shell history would keep.
//!
//! ```text
//! oxrtc auth hash [--algo argon2id|bcrypt|sha256|ha1|ha1-sha256] [--user NAME]
//!                 [--m KIB] [--t PASSES] [--p LANES] [--cost N]
//! ```
//!
//! Argon2id at m=19456 t=2 p=1 (OWASP's floor) is the default; bcrypt at cost 12.
//! `--user` is needed for the Digest keys (`ha1`, `ha1-sha256`: the key holds the
//! user's name), and prints the whole `- user:` entry instead of the bare line.

use std::io::{self, BufRead};

use oxrtc_auth::credential::{Argon2Cost, Options};
use oxrtc_auth::hashing::{
    self, DEFAULT_ARGON2_LANES, DEFAULT_ARGON2_MEMORY_KIB, DEFAULT_ARGON2_PASSES, DEFAULT_BCRYPT_COST, Ha1Algorithm,
    HashError,
};

use crate::cli::{CliError, flag_name};

/// What `oxrtc auth <verb>` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthCommand {
    /// Print a `pass:` line for a password read from the terminal or standard input.
    Hash(HashArgs),
    /// Ask the permission model what a request would get.
    Check(crate::cli_auth_check::CheckArgs),
}

/// The hash to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashArgs {
    /// Which line.
    pub algorithm: Algorithm,
    /// `--user`: the name a Digest key is made for, and the entry printed.
    pub user: Option<String>,
    /// `--m`: Argon2 memory, KiB.
    pub memory_kib: u32,
    /// `--t`: Argon2 passes.
    pub passes: u32,
    /// `--p`: Argon2 lanes.
    pub lanes: u32,
    /// `--cost`: bcrypt cost.
    pub cost: u32,
}

/// The kinds of line `auth hash` makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    /// `argon2:$argon2id$...`
    Argon2id,
    /// `bcrypt:$2y$...`
    Bcrypt,
    /// `sha256:<base64>` (MediaMTX's; unsalted)
    Sha256,
    /// `ha1:<hex>`
    Ha1,
    /// `ha1-sha256:<hex>`
    Ha1Sha256,
}

impl Algorithm {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "argon2id" | "argon2" => Self::Argon2id,
            "bcrypt" => Self::Bcrypt,
            "sha256" => Self::Sha256,
            "ha1" => Self::Ha1,
            "ha1-sha256" => Self::Ha1Sha256,
            _ => return None,
        })
    }
}

/// Reads what follows `auth`.
pub fn parse<I: Iterator<Item = String>>(mut args: I) -> Result<AuthCommand, CliError> {
    match args.next().as_deref() {
        Some("hash") => {}
        Some("check") => return crate::cli_auth_check::parse(args),
        Some(other) => return Err(CliError::Unknown(other.to_owned())),
        None => return Err(CliError::NoAuthVerb),
    }
    let mut out = HashArgs {
        algorithm: Algorithm::Argon2id,
        user: None,
        memory_kib: DEFAULT_ARGON2_MEMORY_KIB,
        passes: DEFAULT_ARGON2_PASSES,
        lanes: DEFAULT_ARGON2_LANES,
        cost: DEFAULT_BCRYPT_COST,
    };
    let mut seen: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        // a word that is no flag may be a password typed where it must not be: it is never quoted
        let Some(name) = flag_name(&arg) else { return Err(CliError::AuthNoWord) };
        let (name, inline) = match name.split_once('=') {
            Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
            None => (name.to_owned(), None),
        };
        if !matches!(name.as_str(), "algo" | "user" | "m" | "t" | "p" | "cost") {
            // the flag's name only: `--password=hunter2` must not print hunter2
            return Err(CliError::Unknown(format!("--{name}")));
        }
        if seen.contains(&name) {
            return Err(CliError::FlagTwice(arg));
        }
        let value = match inline {
            Some(value) => value,
            None => args.next().ok_or_else(|| CliError::MissingValue(arg.clone()))?,
        };
        let number = |value: &str| value.parse::<u32>().map_err(|_| CliError::BadNumber(arg.clone()));
        match name.as_str() {
            "algo" => out.algorithm = Algorithm::parse(&value).ok_or(CliError::BadAlgorithm)?,
            "user" => out.user = Some(value),
            "m" => out.memory_kib = number(&value)?,
            "t" => out.passes = number(&value)?,
            "p" => out.lanes = number(&value)?,
            _ => out.cost = number(&value)?,
        }
        seen.push(name);
    }
    Ok(AuthCommand::Hash(out))
}

/// Why `auth hash` did not print a line.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// The line could not be made (bad password, user or parameters).
    #[error("{0}")]
    Hash(#[from] HashError),
    /// A Digest key was asked for without `--user`.
    #[error("--user is needed for ha1 and ha1-sha256: the key holds the user's name")]
    UserNeeded,
    /// The two entries at the terminal differ.
    #[error("the two passwords differ")]
    Mismatch,
    /// `auth check` could not build its answer (the message names the key, never a value).
    #[error("{0}")]
    Check(String),
    /// Nothing was typed or piped.
    #[error("no password was given")]
    NoPassword,
    /// The terminal or standard input could not be read.
    #[error("cannot read the password: {0}")]
    Read(#[from] io::Error),
}

/// The password: from `terminal` (typed twice through `prompt`, which shows the
/// text it is given and reads without echo) or, when `is_terminal` is false,
/// one line of `stdin`.
pub fn read_password(
    is_terminal: bool,
    stdin: &mut impl BufRead,
    mut prompt: impl FnMut(&str) -> io::Result<String>,
) -> Result<String, AuthError> {
    let password = if is_terminal {
        let first = prompt("Password: ")?;
        let second = prompt("Password again: ")?;
        if first != second {
            return Err(AuthError::Mismatch);
        }
        first
    } else {
        let mut line = String::new();
        if stdin.read_line(&mut line)? == 0 {
            return Err(AuthError::NoPassword);
        }
        let trimmed = line.strip_suffix('\n').map_or(line.as_str(), |t| t.strip_suffix('\r').unwrap_or(t));
        trimmed.to_owned()
    };
    if password.is_empty() {
        return Err(AuthError::NoPassword);
    }
    Ok(password)
}

/// The text to print: the bare line, or with `--user` the `- user:` entry.
pub fn hash(args: &HashArgs, password: &str) -> Result<String, AuthError> {
    if let Some(user) = &args.user
        && (user.is_empty() || user.len() > 256 || user.chars().any(|c| c == ':' || c.is_control()))
    {
        return Err(HashError::BadUser.into());
    }
    let options = Options::default();
    let digest_user = || args.user.as_deref().ok_or(AuthError::UserNeeded);
    let line = match args.algorithm {
        Algorithm::Argon2id => {
            let cost = Argon2Cost { memory_kib: args.memory_kib, passes: args.passes, lanes: args.lanes };
            hashing::argon2id_line(password, cost, &options)?
        }
        Algorithm::Bcrypt => hashing::bcrypt_line(password, args.cost, &options)?,
        Algorithm::Sha256 => hashing::sha256_line(password)?,
        Algorithm::Ha1 => hashing::ha1_line(digest_user()?, password, Ha1Algorithm::Md5)?,
        Algorithm::Ha1Sha256 => hashing::ha1_line(digest_user()?, password, Ha1Algorithm::Sha256)?,
    };
    Ok(match &args.user {
        Some(user) => format!("- user: \"{}\"\n  pass: \"{line}\"", user.replace('\\', "\\\\").replace('"', "\\\"")),
        None => line,
    })
}

#[cfg(test)]
#[path = "cli_auth_tests.rs"]
mod tests;
