//! The command line, as go2rtc's (`-c`/`--config` given any number of times,
//! `-d`/`--daemon`, `-v`/`--version`, Go's flag package also taking `-` or
//! `--` and `=` in place of the space) and MediaMTX's `--validate-conf`
//! (also spelled `--check`, D63, F22LD3: the sources follow, as `-c` gives
//! them); `--print-config`, which shows the configuration that runs; and `service`, which installs, starts, stops,
//! removes and runs oxrtc as a Windows service (`cli_service.rs`, D64).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use oxrtc_api::config::{Layer, MAX_LAYERS};

pub use crate::cli_auth::{Algorithm, AuthCommand, HashArgs};
pub use crate::cli_service::{Account, SERVICE_NAME, ServiceCommand};

/// The help text, printed by `--help` and with every usage error.
pub const USAGE: &str = "usage of oxrtc:

  -c, --config   Path to config file or config string as YAML or JSON, support multiple;
                 a key.sub=value sets one key (log.level=debug).
                 With no -c: the files named by OXRTC_CONFIG (separated as PATH is), else
                 the first oxrtc.yaml in the working directory, beside oxrtc, /usr/local/etc,
                 /usr/etc or /etc/oxrtc, else go2rtc.yaml in the working directory
  -d, --daemon   Run in background (on Windows a detached process of its own)
  -v, --version  Print version and exit
      --validate-conf [SOURCE...]
                 Read the configuration as a start would (sources as -c, or the default
                 ones) without binding anything and exit: 0 when it is valid, 1 when it
                 is not (--check is the same)
      --print-config [SOURCE...]
                 Print the configuration that would run, secrets hidden, each value
                 followed by the source it came from, and exit
      --strict   An unknown key or a ${NAME} that is not set is an error (app.strict)
      --schema   Print the JSON Schema of the configuration file (draft-07) and exit
  -h, --help     Print this text and exit

  auth hash [--algo argon2id|bcrypt|sha256|ha1|ha1-sha256] [--user <name>] [--m <KiB> --t <n> --p <n>] [--cost <n>]
                 Print the pass: line to paste into auth.users for a password typed twice
                 at the terminal (or read from standard input), never from an argument

  auth check -c <file> --action <a> --ip <address> --protocol <p> [--path <stream>] [--user <name> --password-stdin] [--query <raw>] [--user-agent <text>]
                 Ask the permission model what a request would get, with the users of the
                 file the listeners will use: prints allow or deny and the rule, exit 0 or 1

  service install|uninstall|start|stop -c <file> [-name <service>]
          [-account localservice|networkservice|localsystem] [-log <file>]
                 Run oxrtc as a Windows service (from an administrator's prompt)";

/// The file looked for first, in several places, when no `-c` is given.
pub const DEFAULT_FILE: &str = "oxrtc.yaml";

/// go2rtc's name, looked for last and only in the working directory, so that
/// a go2rtc directory runs unchanged.
pub const GO2RTC_FILE: &str = "go2rtc.yaml";

/// The environment variable naming the configuration files of a run with no
/// `-c`, separated as `PATH` is (`;` on Windows, `:` elsewhere).
pub const CONFIG_ENV: &str = "OXRTC_CONFIG";

/// The places a Unix system keeps its configuration (MediaMTX's search).
pub const SYSTEM_FILES: [&str; 3] = ["/usr/local/etc/oxrtc.yaml", "/usr/etc/oxrtc.yaml", "/etc/oxrtc/oxrtc.yaml"];

/// What `--version` prints: go2rtc's line (`go2rtc version 1.9.15
/// windows/amd64`) with this program's name, so that a tool reading the
/// version after the word `version` (openIVR's `install.py`) reads ours,
/// and the platform in Go's words.
pub fn version_line(version: &str) -> String {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        other => other,
    };
    format!("oxrtc version {version} {}/{arch}", std::env::consts::OS)
}

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Run with these configuration pieces (none: the default file).
    Run {
        /// The `-c` arguments, in order; empty when none was given.
        layers: Vec<Layer>,
        /// `-d`.
        daemon: bool,
        /// `--strict`: `app.strict` is set after every other source.
        strict: bool,
    },
    /// Print the version and exit.
    Version,
    /// Print the help and exit.
    Help,
    /// Print the configuration file's JSON Schema and exit.
    Schema,
    /// `--validate-conf [SOURCE...]`: read the configuration as a start would,
    /// bind nothing, say whether it is valid.
    Validate {
        /// The sources, as for a run (none: the default ones).
        layers: Vec<Layer>,
        /// `--strict`.
        strict: bool,
    },
    /// `--print-config [SOURCE...]`: the configuration that would run.
    Print {
        /// The sources, as for a run (none: the default ones).
        layers: Vec<Layer>,
        /// `--strict`.
        strict: bool,
    },
    /// Install, start, stop, remove or run (what the service control manager
    /// starts) the Windows service.
    Service(ServiceCommand),
    /// `auth hash`: print a credential line for a password read from the terminal.
    Auth(AuthCommand),
}

/// Why the command line is unusable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CliError {
    /// Nothing named a configuration and no default file is in the working directory.
    #[error("no configuration file: give one with -c, or put oxrtc.yaml or go2rtc.yaml in the working directory")]
    NoConfig,
    /// `-c` was not given, `OXRTC_CONFIG` is not set and none of the default places holds a file.
    #[error("no configuration file: give one with -c or OXRTC_CONFIG; looked for {0}")]
    NothingFound(String),
    /// `OXRTC_CONFIG` names more files than a configuration is made of.
    #[error("{CONFIG_ENV} names more than {MAX_LAYERS} files")]
    TooManyInEnv,
    /// A flag came last, without its value.
    #[error("{0} needs a value")]
    MissingValue(String),
    /// An argument this program does not know.
    #[error("unknown argument {0:?}")]
    Unknown(String),
    /// `--validate-conf` (or `--check`) and `--print-config` given together, or one twice.
    #[error("--validate-conf and --print-config are each given once, and not together")]
    OneMode,
    /// More `-c` than a configuration is made of.
    #[error("at most {MAX_LAYERS} -c are read")]
    TooMany,
    /// A `-c` that is a `key.sub=value` with an empty key or too many keys.
    #[error("-c: a key.sub=value has 2 to {max} keys, none empty", max = oxrtc_api::config::MAX_SET_DEPTH)]
    BadSet,
    /// `service` with no verb, or one this program does not know.
    #[error("service needs install, uninstall, start or stop (run is the service manager's)")]
    NoServiceVerb,
    /// A flag of `service` given twice (`-name`, `-account`, `-log`, `-c`).
    #[error("{0} is given twice")]
    FlagTwice(String),
    /// A flag this `service` verb does not take.
    #[error("{flag} does not apply to service {verb}")]
    NotForVerb {
        /// The verb that was asked for.
        verb: String,
        /// The flag it does not take.
        flag: String,
    },
    /// A service name the service control manager would refuse or that is not one word.
    #[error("the service name {0:?} is not 1 to 64 letters, digits, - . or _")]
    BadName(String),
    /// `auth` with no verb.
    #[error("auth needs a verb: hash or check")]
    NoAuthVerb,
    /// A word of `auth hash` that is no flag: never quoted, it may be a password.
    #[error("auth hash takes flags only: the password is typed at the terminal or piped in, never an argument")]
    AuthNoWord,
    /// A flag of `auth hash` that wants a number and was given something else.
    #[error("{0} wants a whole number")]
    BadNumber(String),
    /// `--algo` is none of argon2id, bcrypt, sha256, ha1, ha1-sha256.
    #[error("--algo is none of argon2id, bcrypt, sha256, ha1, ha1-sha256")]
    BadAlgorithm,
    /// `auth check` lacks a flag it needs.
    #[error("auth check needs {0}")]
    AuthCheckNeeds(&'static str),
    /// A flag of `auth check` whose value is not one of its words or an address.
    #[error("{0} is not given a valid value")]
    BadChoice(String),
    /// `-account` is none of the three.
    #[error("the account {0:?} is none of localservice, networkservice, localsystem")]
    BadAccount(String),
}

/// The name of a flag without its one or two leading dashes, or `None` for
/// something that is not a flag.
pub(crate) fn flag_name(arg: &str) -> Option<&str> {
    let name = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-'))?;
    (!name.is_empty() && !name.starts_with('-')).then_some(name)
}

/// Parses the arguments that follow the program name. It stops at the first
/// error and reads at most [`MAX_LAYERS`] `-c`.
pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Command, CliError> {
    let mut args = args.into_iter().peekable();
    if args.peek().map(String::as_str) == Some("auth") {
        args.next();
        return crate::cli_auth::parse(args).map(Command::Auth);
    }
    if args.peek().map(String::as_str) == Some("service") {
        args.next();
        return crate::cli_service::parse(args).map(Command::Service);
    }
    let mut layers: Vec<Layer> = Vec::new();
    let mut daemon = false;
    let mut mode: Option<Mode> = None;
    let mut strict = false;
    while let Some(arg) = args.next() {
        let Some(name) = flag_name(&arg) else {
            // The sources of a check or a print follow it, as a go2rtc's `-c` would give them.
            if mode.is_some() {
                push_layer(&mut layers, &arg)?;
                continue;
            }
            return Err(CliError::Unknown(arg));
        };
        let (name, inline) = match name.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (name, None),
        };
        match name {
            "version" | "v" if inline.is_none() => return Ok(Command::Version),
            "help" | "h" if inline.is_none() => return Ok(Command::Help),
            "schema" if inline.is_none() => return Ok(Command::Schema),
            "daemon" | "d" if inline.is_none() => daemon = true,
            "strict" if inline.is_none() => strict = true,
            "validate-conf" | "check" | "print-config" if inline.is_none() => {
                let this = if name == "print-config" { Mode::Print } else { Mode::Validate };
                if mode.replace(this).is_some() {
                    return Err(CliError::OneMode);
                }
            }
            "validate-conf" | "check" | "print-config" => {
                let this = if name == "print-config" { Mode::Print } else { Mode::Validate };
                if mode.replace(this).is_some() {
                    return Err(CliError::OneMode);
                }
                match inline.filter(|value| !value.is_empty()) {
                    Some(value) => push_layer(&mut layers, &value)?,
                    None => return Err(CliError::MissingValue(arg)),
                }
            }
            "config" | "c" => {
                let value = match inline {
                    Some(value) => value,
                    None => args.next().ok_or_else(|| CliError::MissingValue(arg.clone()))?,
                };
                if value.is_empty() {
                    return Err(CliError::MissingValue(arg));
                }
                push_layer(&mut layers, &value)?;
            }
            _ => return Err(CliError::Unknown(arg)),
        }
    }
    match mode {
        Some(Mode::Validate) => Ok(Command::Validate { layers, strict }),
        Some(Mode::Print) => Ok(Command::Print { layers, strict }),
        None => Ok(Command::Run { layers, daemon, strict }),
    }
}

/// What a flag that reads the configuration and exits asks for.
#[derive(Clone, Copy)]
enum Mode {
    Validate,
    Print,
}

/// One more source, as `-c` reads it.
fn push_layer(layers: &mut Vec<Layer>, value: &str) -> Result<(), CliError> {
    if layers.len() >= MAX_LAYERS {
        return Err(CliError::TooMany);
    }
    layers.push(Layer::of_argument(value).map_err(|_| CliError::BadSet)?);
    Ok(())
}

/// The places a run with no `-c` and no `OXRTC_CONFIG` looks in, in order:
/// `oxrtc.yaml` in `dir` (the working directory), beside the executable
/// (`exe_dir`), in each of `system`, then `go2rtc.yaml` in `dir`.
pub fn default_places(dir: &Path, exe_dir: Option<&Path>, system: &[PathBuf]) -> Vec<PathBuf> {
    let mut places = vec![dir.join(DEFAULT_FILE)];
    places.extend(exe_dir.map(|exe| exe.join(DEFAULT_FILE)));
    places.extend(system.iter().cloned());
    places.push(dir.join(GO2RTC_FILE));
    places
}

/// What a run with no `-c` reads: the files `env` (the value of
/// [`CONFIG_ENV`]) names, else the first of [`default_places`] that is a
/// file. An entry of `env` that is empty is skipped, one that names no file
/// is kept (a missing file is a warning at load, as go2rtc's is). Nothing
/// found is an error that lists every place looked in.
pub fn default_layers(
    env: Option<&OsStr>,
    dir: &Path,
    exe_dir: Option<&Path>,
    system: &[PathBuf],
) -> Result<Vec<Layer>, CliError> {
    if let Some(env) = env {
        let named: Vec<Layer> =
            std::env::split_paths(env).filter(|path| !path.as_os_str().is_empty()).map(Layer::File).collect();
        if named.len() > MAX_LAYERS {
            return Err(CliError::TooManyInEnv);
        }
        if !named.is_empty() {
            return Ok(named);
        }
    }
    let places = default_places(dir, exe_dir, system);
    match places.iter().find(|path| path.is_file()) {
        Some(path) => Ok(vec![Layer::File(path.clone())]),
        None => {
            let shown: Vec<String> = places.iter().map(|path| path.display().to_string()).collect();
            Err(CliError::NothingFound(shown.join(", ")))
        }
    }
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod tests;
