//! The command line: go2rtc's `-config <path>` (Go's flag package also takes
//! `--config`, and `=` in place of the space), `--version`, and `service`,
//! which installs, starts, stops, removes and runs oxrtc as a Windows service.

use std::path::PathBuf;

/// One line of help, printed with every usage error.
pub const USAGE: &str = "usage: oxrtc -config <path> | --version | service install|uninstall|start|stop -config <path> [-name <service>] [-account <localservice|networkservice|localsystem>] [-log <file>]";

/// The service's default name, as the service control manager lists it.
pub const SERVICE_NAME: &str = "oxrtc";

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
    /// Run with this configuration file.
    Run(PathBuf),
    /// Print the version and exit.
    Version,
    /// Install, start, stop, remove or run (what the service control manager
    /// starts) the Windows service.
    Service(ServiceCommand),
}

/// The account a service runs under. None of them needs a password, and
/// none is an administrator's: `LocalService` is the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Account {
    /// `NT AUTHORITY\LocalService`: no privilege, anonymous on the network.
    LocalService,
    /// `NT AUTHORITY\NetworkService`: the computer's own credentials on the network.
    NetworkService,
    /// `LocalSystem`: every privilege. For a machine where nothing else reads the configuration.
    LocalSystem,
}

impl Account {
    /// The name the service control manager takes; `None` is LocalSystem.
    pub fn account_name(self) -> Option<&'static str> {
        match self {
            Self::LocalService => Some("NT AUTHORITY\\LocalService"),
            Self::NetworkService => Some("NT AUTHORITY\\NetworkService"),
            Self::LocalSystem => None,
        }
    }
}

/// What `oxrtc service <verb>` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceCommand {
    /// Register the service: starts at boot (delayed), restarts after a failure.
    Install {
        /// The service's name (`-name`, `oxrtc` by default).
        name: String,
        /// The configuration file it will run from.
        config: PathBuf,
        /// The account it runs as.
        account: Account,
        /// The log file (`-log`), `oxrtc.log` beside the configuration by default.
        log: Option<PathBuf>,
    },
    /// Stop the service if it runs, and remove it.
    Uninstall {
        /// The service's name.
        name: String,
    },
    /// Start an installed service.
    Start {
        /// The service's name.
        name: String,
    },
    /// Stop a running service.
    Stop {
        /// The service's name.
        name: String,
    },
    /// What the service control manager runs (`oxrtc service run`): not for a person.
    Run {
        /// The service's name.
        name: String,
        /// The configuration file.
        config: PathBuf,
        /// The log file, if `-log` was given.
        log: Option<PathBuf>,
    },
}

/// Why the command line is unusable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CliError {
    /// No `-config` was given.
    #[error("no configuration file given")]
    NoConfig,
    /// `-config` came last, without its value.
    #[error("{0} needs a path")]
    MissingValue(String),
    /// An argument this program does not know.
    #[error("unknown argument {0:?}")]
    Unknown(String),
    /// `-config` given twice.
    #[error("the configuration file is given twice")]
    Twice,
    /// `service` with no verb, or one this program does not know.
    #[error("service needs install, uninstall, start or stop (run is the service manager's)")]
    NoServiceVerb,
    /// A flag given twice (`-name`, `-account`, `-log`).
    #[error("{0} is given twice")]
    FlagTwice(String),
    /// A flag this verb does not take.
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
    /// `-account` is none of the three.
    #[error("the account {0:?} is none of localservice, networkservice, localsystem")]
    BadAccount(String),
}

/// The name of a flag without its one or two leading dashes, or `None` for
/// something that is not a flag.
fn flag_name(arg: &str) -> Option<&str> {
    let name = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-'))?;
    (!name.is_empty() && !name.starts_with('-')).then_some(name)
}

/// Parses the arguments that follow the program name. It stops at the first
/// error, and a second `-config` is one, so it reads at most three arguments.
pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Command, CliError> {
    let mut args = args.into_iter().peekable();
    if args.peek().map(String::as_str) == Some("service") {
        args.next();
        return parse_service(args).map(Command::Service);
    }
    let mut config: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        let Some(name) = flag_name(&arg) else { return Err(CliError::Unknown(arg)) };
        let (name, inline) = match name.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (name, None),
        };
        match name {
            "version" if inline.is_none() => return Ok(Command::Version),
            "config" => {
                let value = match inline {
                    Some(value) => value,
                    None => args.next().ok_or_else(|| CliError::MissingValue(arg.clone()))?,
                };
                if value.is_empty() {
                    return Err(CliError::MissingValue(arg));
                }
                if config.replace(PathBuf::from(value)).is_some() {
                    return Err(CliError::Twice);
                }
            }
            _ => return Err(CliError::Unknown(arg)),
        }
    }
    config.map(Command::Run).ok_or(CliError::NoConfig)
}

/// A flag's value: after `=`, or the next argument.
fn flag_value(arg: &str, inline: Option<String>, args: &mut impl Iterator<Item = String>) -> Result<String, CliError> {
    let value = match inline {
        Some(value) => value,
        None => args.next().ok_or_else(|| CliError::MissingValue(arg.to_owned()))?,
    };
    if value.is_empty() { Err(CliError::MissingValue(arg.to_owned())) } else { Ok(value) }
}

/// A service name: what `sc.exe` takes without quoting, at most 64 characters.
fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

/// `install|uninstall|start|stop|run` and its flags (after the word `service`).
fn parse_service(mut args: impl Iterator<Item = String>) -> Result<ServiceCommand, CliError> {
    let verb = args.next().ok_or(CliError::NoServiceVerb)?;
    if !matches!(verb.as_str(), "install" | "uninstall" | "start" | "stop" | "run") {
        return Err(CliError::NoServiceVerb);
    }
    let (mut name, mut config, mut account, mut log) =
        (None::<String>, None::<PathBuf>, None::<Account>, None::<PathBuf>);
    while let Some(arg) = args.next() {
        let Some(flag) = flag_name(&arg) else { return Err(CliError::Unknown(arg)) };
        let (flag, inline) = match flag.split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_owned())),
            None => (flag, None),
        };
        match (flag, verb.as_str()) {
            ("name", _) | ("config" | "log", "install" | "run") | ("account", "install") => {}
            ("config" | "account" | "log", _) => {
                return Err(CliError::NotForVerb { verb: verb.clone(), flag: format!("-{flag}") });
            }
            _ => return Err(CliError::Unknown(arg)),
        }
        let value = flag_value(&arg, inline, &mut args)?;
        let twice = match flag {
            "name" => name.replace(value).is_some(),
            "config" => config.replace(PathBuf::from(value)).is_some(),
            "log" => log.replace(PathBuf::from(value)).is_some(),
            _ => {
                let parsed = match value.to_ascii_lowercase().as_str() {
                    "localservice" => Account::LocalService,
                    "networkservice" => Account::NetworkService,
                    "localsystem" | "system" => Account::LocalSystem,
                    _ => return Err(CliError::BadAccount(value)),
                };
                account.replace(parsed).is_some()
            }
        };
        if twice {
            return Err(CliError::FlagTwice(format!("-{flag}")));
        }
    }
    let name = name.unwrap_or_else(|| SERVICE_NAME.to_owned());
    if !valid_name(&name) {
        return Err(CliError::BadName(name));
    }
    Ok(match verb.as_str() {
        "install" => ServiceCommand::Install {
            name,
            config: config.ok_or(CliError::NoConfig)?,
            account: account.unwrap_or(Account::LocalService),
            log,
        },
        "run" => ServiceCommand::Run { name, config: config.ok_or(CliError::NoConfig)?, log },
        "uninstall" => ServiceCommand::Uninstall { name },
        "start" => ServiceCommand::Start { name },
        _ => ServiceCommand::Stop { name },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command, CliError> {
        parse(args.iter().map(|a| (*a).to_owned()))
    }

    #[test]
    fn every_spelling_of_the_config_flag() {
        for args in [&["-config", "a.yaml"][..], &["--config", "a.yaml"], &["-config=a.yaml"], &["--config=a.yaml"]] {
            assert_eq!(run(args), Ok(Command::Run(PathBuf::from("a.yaml"))), "{args:?}");
        }
        assert_eq!(
            run(&["-config", "C:/with space/go2rtc.yaml"]),
            Ok(Command::Run("C:/with space/go2rtc.yaml".into()))
        );
    }

    #[test]
    fn version_wins_whatever_comes_after() {
        assert_eq!(run(&["--version"]), Ok(Command::Version));
        assert_eq!(run(&["-version"]), Ok(Command::Version));
        assert_eq!(run(&["--version", "junk"]), Ok(Command::Version));
    }

    #[test]
    fn the_version_line_reads_like_go2rtcs() {
        let line = version_line("0.1.0");
        let words: Vec<&str> = line.split(' ').collect();
        assert_eq!(words.get(..3), Some(&["oxrtc", "version", "0.1.0"][..]), "{line}");
        let platform = words.get(3).copied().unwrap_or_default();
        assert!(
            ["windows/amd64", "linux/amd64", "linux/arm64"].contains(&platform)
                || cfg!(not(any(windows, target_os = "linux"))),
            "{line}"
        );
        assert_eq!(words.len(), 4, "{line}");
    }

    fn service(args: &[&str]) -> Result<ServiceCommand, CliError> {
        match run(args) {
            Ok(Command::Service(command)) => Ok(command),
            Ok(other) => panic!("not a service command: {other:?}"),
            Err(error) => Err(error),
        }
    }

    #[test]
    fn the_service_verbs_and_their_flags() {
        assert_eq!(
            service(&["service", "install", "-config", "C:/ProgramData/oxrtc/oxrtc.yaml"]),
            Ok(ServiceCommand::Install {
                name: "oxrtc".into(),
                config: "C:/ProgramData/oxrtc/oxrtc.yaml".into(),
                account: Account::LocalService,
                log: None,
            })
        );
        assert_eq!(
            service(&[
                "service",
                "install",
                "--config=a.yaml",
                "-name",
                "cam2",
                "-account=LocalSystem",
                "-log",
                "l.log"
            ]),
            Ok(ServiceCommand::Install {
                name: "cam2".into(),
                config: "a.yaml".into(),
                account: Account::LocalSystem,
                log: Some("l.log".into()),
            })
        );
        assert_eq!(service(&["service", "uninstall"]), Ok(ServiceCommand::Uninstall { name: "oxrtc".into() }));
        assert_eq!(service(&["service", "start", "-name=x"]), Ok(ServiceCommand::Start { name: "x".into() }));
        assert_eq!(service(&["service", "stop"]), Ok(ServiceCommand::Stop { name: "oxrtc".into() }));
        assert_eq!(
            service(&["service", "run", "-config", "a.yaml", "-log", "b.log"]),
            Ok(ServiceCommand::Run { name: "oxrtc".into(), config: "a.yaml".into(), log: Some("b.log".into()) })
        );
    }

    #[test]
    fn the_accounts_are_the_three_that_need_no_password() {
        for (word, account) in [
            ("localservice", Account::LocalService),
            ("NetworkService", Account::NetworkService),
            ("system", Account::LocalSystem),
            ("LOCALSYSTEM", Account::LocalSystem),
        ] {
            let parsed = service(&["service", "install", "-config", "a", "-account", word]);
            assert!(matches!(parsed, Ok(ServiceCommand::Install { account: found, .. }) if found == account), "{word}");
        }
        assert_eq!(
            service(&["service", "install", "-config", "a", "-account", "Administrator"]),
            Err(CliError::BadAccount("Administrator".into()))
        );
        assert_eq!(Account::LocalSystem.account_name(), None);
        assert_eq!(Account::LocalService.account_name(), Some("NT AUTHORITY\\LocalService"));
        assert_eq!(Account::NetworkService.account_name(), Some("NT AUTHORITY\\NetworkService"));
    }

    #[test]
    fn service_usage_errors() {
        assert_eq!(service(&["service"]), Err(CliError::NoServiceVerb));
        assert_eq!(service(&["service", "restart"]), Err(CliError::NoServiceVerb));
        assert_eq!(service(&["service", "install"]), Err(CliError::NoConfig));
        assert_eq!(service(&["service", "run"]), Err(CliError::NoConfig));
        assert_eq!(service(&["service", "install", "-config"]), Err(CliError::MissingValue("-config".into())));
        assert_eq!(service(&["service", "install", "-config="]), Err(CliError::MissingValue("-config=".into())));
        assert_eq!(
            service(&["service", "install", "-config", "a", "-config", "b"]),
            Err(CliError::FlagTwice("-config".into()))
        );
        assert_eq!(
            service(&["service", "install", "-config", "a", "-name", "x", "-name", "y"]),
            Err(CliError::FlagTwice("-name".into()))
        );
        // A flag the verb does not take, and one nobody takes.
        assert_eq!(
            service(&["service", "uninstall", "-config", "a"]),
            Err(CliError::NotForVerb { verb: "uninstall".into(), flag: "-config".into() })
        );
        assert_eq!(
            service(&["service", "run", "-config", "a", "-account", "localsystem"]),
            Err(CliError::NotForVerb { verb: "run".into(), flag: "-account".into() })
        );
        assert_eq!(service(&["service", "start", "-force"]), Err(CliError::Unknown("-force".into())));
        assert_eq!(service(&["service", "start", "oxrtc"]), Err(CliError::Unknown("oxrtc".into())));
    }

    #[test]
    fn a_service_name_is_one_word_the_service_manager_takes() {
        for bad in ["", "with space", "a/b", "a\\b", "x;y", &"n".repeat(65)] {
            let parsed = service(&["service", "start", &format!("-name={bad}")]);
            assert!(matches!(parsed, Err(CliError::BadName(_) | CliError::MissingValue(_))), "{bad:?}: {parsed:?}");
        }
        assert!(service(&["service", "start", &format!("-name={}", "n".repeat(64))]).is_ok());
        assert!(service(&["service", "start", "-name=Oxrtc-2_b.c"]).is_ok());
    }

    #[test]
    fn a_service_word_after_a_flag_is_not_the_service_command() {
        // Only the first argument names it: `-config service` is a file called service.
        assert_eq!(run(&["-config", "service"]), Ok(Command::Run(PathBuf::from("service"))));
        assert_eq!(run(&["service"]), Err(CliError::NoServiceVerb));
    }

    #[test]
    fn usage_errors() {
        assert_eq!(run(&[]), Err(CliError::NoConfig));
        assert_eq!(run(&["-config"]), Err(CliError::MissingValue("-config".into())));
        assert_eq!(run(&["--config="]), Err(CliError::MissingValue("--config=".into())));
        assert_eq!(run(&["a.yaml"]), Err(CliError::Unknown("a.yaml".into())));
        assert_eq!(run(&["-daemon"]), Err(CliError::Unknown("-daemon".into())));
        assert_eq!(run(&["---config", "a"]), Err(CliError::Unknown("---config".into())));
        assert_eq!(run(&["-version=1"]), Err(CliError::Unknown("-version=1".into())));
        assert_eq!(run(&["-config", "a", "-config", "b"]), Err(CliError::Twice));
    }
}
