//! `oxrtc service install|uninstall|start|stop|run`: the arguments of the
//! Windows service mode (`service.rs`, D64). Parsed on every platform, so that
//! the argument handling is tested wherever the tests run; only Windows acts
//! on it.

use std::path::PathBuf;

use crate::cli::{CliError, flag_name};

/// The service's default name, as the service control manager lists it.
pub const SERVICE_NAME: &str = "oxrtc";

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

/// `install|uninstall|start|stop|run` and its flags (the arguments after the
/// word `service`). The configuration is `-config` or `-c`: one file, as the
/// service runs from one.
pub fn parse(mut args: impl Iterator<Item = String>) -> Result<ServiceCommand, CliError> {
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
        let flag = if flag == "c" { "config" } else { flag };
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

/// The directory a service works from: the configuration's own. A service
/// starts in `C:\Windows\System32`, where a relative path of the configuration
/// (`file:secrets/pass`, `hass.config`, a log or recording directory) would be
/// read, or written, in the system's directory; beside the configuration it
/// finds what the operator put there. `None` when the path has no directory
/// part (a file name alone: the process's own directory is then right).
pub fn working_directory(config: &std::path::Path) -> Option<PathBuf> {
    let parent = config.parent()?;
    if parent.as_os_str().is_empty() { None } else { Some(parent.to_owned()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Command, parse as parse_line};

    fn service(args: &[&str]) -> Result<ServiceCommand, CliError> {
        match parse_line(args.iter().map(|a| (*a).to_owned())) {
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
        // go2rtc's short flag is taken too.
        assert_eq!(
            service(&["service", "install", "-c", "a.yaml"]),
            Ok(ServiceCommand::Install {
                name: "oxrtc".into(),
                config: "a.yaml".into(),
                account: Account::LocalService,
                log: None,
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
            service(&["service", "install", "-config", "a", "-c", "b"]),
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
        // Only the first argument names it: `-c service` is a piece of configuration.
        assert!(matches!(parse_line(["-c".to_owned(), "service".to_owned()]), Ok(Command::Run { .. })));
        assert_eq!(parse_line(["service".to_owned()]), Err(CliError::NoServiceVerb));
    }

    #[test]
    fn a_service_works_from_the_directory_of_its_configuration() {
        use std::path::Path;
        #[cfg(windows)]
        assert_eq!(
            working_directory(Path::new("C:\\ProgramData\\oxrtc\\oxrtc.yaml")),
            Some(PathBuf::from("C:\\ProgramData\\oxrtc"))
        );
        assert_eq!(working_directory(Path::new("/etc/oxrtc/oxrtc.yaml")), Some(PathBuf::from("/etc/oxrtc")));
        assert_eq!(working_directory(Path::new("oxrtc.yaml")), None);
        assert_eq!(working_directory(Path::new("")), None);
    }
}
