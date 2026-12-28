//! `oxrtc [-c <config>]...`: the media gateway.
//!
//! Exit codes: 0 after a signal-driven stop, 1 when the server cannot start
//! (configuration, a port in use) or `--check` found the file wrong, 2 for a
//! usage error, the code `POST /api/exit?code=` gave (0 to 125) when the API
//! asked for it.
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use oxrtc::cli::{self, CliError, Command};
use oxrtc::daemon::{self, Daemon};
use oxrtc::logging;
use oxrtc::{VERSION, supervisor};
use oxrtc::{cli_auth, cli_auth_check};
use oxrtc_api::config::Layer;
use oxrtc_core::CancellationToken;

fn main() -> ExitCode {
    let args: Result<Vec<String>, _> = std::env::args_os().skip(1).map(|a| a.into_string()).collect();
    let Ok(args) = args else {
        eprintln!("oxrtc: an argument is not valid UTF-8\n{}", cli::USAGE);
        return ExitCode::from(2);
    };
    let layers = match cli::parse(args.iter().cloned()) {
        Ok(Command::Version) => {
            println!("{}", cli::version_line(VERSION));
            return ExitCode::SUCCESS;
        }
        Ok(Command::Help) => {
            println!("{}", cli::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(Command::Schema) => {
            print!("{}", oxrtc_api::config::schema::schema_text());
            return ExitCode::SUCCESS;
        }
        Ok(Command::Validate { layers, strict }) => return validate(layers, strict),
        Ok(Command::Print { layers, strict }) => return print_config(layers, strict),
        Ok(Command::Service(command)) => return service(command),
        Ok(Command::Auth(command)) => return auth(command),
        Ok(Command::Run { layers, daemon, strict }) => match with_default(layers).map(|l| with_strict(l, strict)) {
            Ok(layers) if daemon => {
                // A configuration a start would refuse is said here, to the terminal that asked:
                // the background run has none, and go2rtc exits 0 whatever its child does.
                if !daemon::is_daemon()
                    && let Err(error) = oxrtc::check::check_layers(&layers)
                {
                    eprintln!("ERR: {error}");
                    return ExitCode::FAILURE;
                }
                match daemon::detach(&args) {
                    Daemon::Here => layers,
                    Daemon::Started(pid) => {
                        println!("Running in daemon mode with PID: {pid}");
                        return ExitCode::SUCCESS;
                    }
                    Daemon::Unsupported => {
                        println!("{}", daemon::UNSUPPORTED);
                        return ExitCode::FAILURE;
                    }
                    Daemon::Failed(error) => {
                        println!("Failed to start daemon: {error}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            Ok(layers) => layers,
            Err(error) => return usage_error(&error),
        },
        Err(error) => return usage_error(&error),
    };
    // Counted, with where and never what, for `oxrtc_panics_total` and `GET /api/stack` (F21D4).
    oxrtc_core::panics::install();
    let logs = match logging::init() {
        Ok(logs) => logs,
        Err(error) => {
            eprintln!("oxrtc: cannot install the logger: {error}");
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            tracing::error!("cannot start the runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    let code = runtime.block_on(async {
        // Ctrl+C or SIGTERM cancel the token the server runs under.
        let stop = CancellationToken::new();
        let on_signal = stop.clone();
        tokio::spawn(async move {
            stop_signal().await;
            on_signal.cancel();
        });
        reopen_logs_on_signal(logs.reopener());
        ExitCode::from(supervisor::serve(&layers, &logs, stop, || {}).await)
    });
    // Nothing left to wait for once the servers are down; with the 4 s task
    // deadline the stop stays inside the 5 s openIVR gives before a kill.
    runtime.shutdown_timeout(Duration::from_millis(500));
    code
}

fn usage_error(error: &CliError) -> ExitCode {
    eprintln!("oxrtc: {error}\n{}", cli::USAGE);
    ExitCode::from(2)
}

/// The pieces the command line named, or else the default configuration
/// (`OXRTC_CONFIG`, then `oxrtc.yaml` in the working directory, beside the
/// executable and in the system's places, then `go2rtc.yaml`; see
/// `cli::default_layers`).
fn with_default(layers: Vec<Layer>) -> Result<Vec<Layer>, CliError> {
    if !layers.is_empty() {
        return Ok(layers);
    }
    let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    let system: Vec<PathBuf> =
        if cfg!(unix) { cli::SYSTEM_FILES.iter().map(PathBuf::from).collect() } else { Vec::new() };
    match cli::default_layers(std::env::var_os(cli::CONFIG_ENV).as_deref(), Path::new("."), exe_dir.as_deref(), &system)
    {
        // No file anywhere, but `OXRTC_*` variables: they are the configuration
        // (the Docker case). A variable that cannot be read is reported by the
        // load, which names it.
        Err(CliError::NothingFound(_)) if environment_configures() => Ok(Vec::new()),
        found => found,
    }
}

/// Whether the environment sets, or tries to set, a key.
fn environment_configures() -> bool {
    use oxrtc_api::config::overrides;
    !matches!(overrides::from_process().and_then(|vars| overrides::apply(&vars)), Ok(applied) if applied.pieces.is_empty())
}

/// `--strict` is `app.strict=true`, the last source: it beats a file that
/// says `false`, and a reload keeps it (the engine reads the same sources).
fn with_strict(mut layers: Vec<Layer>, strict: bool) -> Vec<Layer> {
    if strict {
        layers.push(Layer::Set { path: vec!["app".into(), "strict".into()], value: "true".into() });
    }
    layers
}

/// `--validate-conf`: what a start would say of the sources, without starting,
/// in MediaMTX's words (`configuration ... is valid`, `ERR: <error>`).
fn validate(layers: Vec<Layer>, strict: bool) -> ExitCode {
    let layers = match with_default(layers) {
        Ok(layers) => layers,
        Err(error) => return usage_error(&error),
    };
    for (index, source) in oxrtc::check::describe(&layers).iter().enumerate() {
        println!("configuration source {}: {source}", index + 1);
    }
    match oxrtc::check::check_layers(&with_strict(layers, strict)) {
        Ok(warnings) => {
            for warning in warnings {
                println!("warning: {warning}");
            }
            println!("configuration is valid");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("ERR: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `--print-config`: the effective configuration, secrets hidden, each value
/// followed by its source. The YAML goes to standard output and nothing else
/// does; the warnings go to standard error.
fn print_config(layers: Vec<Layer>, strict: bool) -> ExitCode {
    let layers = match with_default(layers) {
        Ok(layers) => with_strict(layers, strict),
        Err(error) => return usage_error(&error),
    };
    match oxrtc_api::config::load_layers_tree(&layers) {
        Ok(loaded) => {
            for warning in &loaded.warnings {
                eprintln!("warning: {warning}");
            }
            print!("{}", loaded.effective().to_yaml());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("ERR: {}", oxrtc_core::spec::redact(&error.to_string()));
            ExitCode::FAILURE
        }
    }
}

/// `oxrtc auth hash`: the password from the terminal (twice, no echo) or from
/// standard input, the line on standard output, everything else on standard error.
fn auth(command: cli::AuthCommand) -> ExitCode {
    use std::io::IsTerminal;
    let args = match command {
        cli::AuthCommand::Hash(args) => args,
        cli::AuthCommand::Check(args) => {
            return match cli_auth_check::run(&args, &mut std::io::stdin().lock()) {
                Ok((allowed, line)) => {
                    println!("{line}");
                    if allowed { ExitCode::SUCCESS } else { ExitCode::FAILURE }
                }
                Err(error) => {
                    eprintln!("oxrtc: {error}");
                    ExitCode::from(2)
                }
            };
        }
    };
    let stdin = std::io::stdin();
    let terminal = stdin.is_terminal();
    let prompt = |text: &str| rpassword::prompt_password(text);
    let result = cli_auth::read_password(terminal, &mut stdin.lock(), prompt).and_then(|pw| cli_auth::hash(&args, &pw));
    match result {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("oxrtc: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `oxrtc service ...`: Windows only; the service control manager and
/// `service.rs` do the rest.
#[cfg(windows)]
fn service(command: cli::ServiceCommand) -> ExitCode {
    oxrtc::service::main(command)
}

#[cfg(not(windows))]
fn service(_: cli::ServiceCommand) -> ExitCode {
    eprintln!("oxrtc: a service is a Windows thing; on Linux run packaging/systemd/oxrtc.service (docs/PACKAGING.md)");
    ExitCode::from(2)
}

/// `SIGUSR1` reopens the log files: what `logrotate`'s `postrotate` sends
/// after it renamed one (`SIGHUP` keeps meaning reload). No other system has
/// the signal; `POST /api/log/reopen` is for them.
#[cfg(unix)]
fn reopen_logs_on_signal(reopener: logging::Reopener) {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::user_defined1()) {
        Ok(mut usr1) => {
            tokio::spawn(async move {
                while usr1.recv().await.is_some() {
                    let files = reopener.reopen();
                    tracing::info!(sinks = files, "SIGUSR1: reopening the log files");
                }
            });
        }
        Err(error) => tracing::warn!("cannot listen for SIGUSR1: {error}"),
    }
}

#[cfg(not(unix))]
fn reopen_logs_on_signal(_reopener: logging::Reopener) {}

/// Waits for Ctrl+C, or SIGTERM on Unix (Ctrl+Break, console close and
/// system shutdown on Windows). If no signal can be listened to, waits
/// forever: stopping at once would be worse than needing a kill.
async fn stop_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!("cannot listen for Ctrl+C: {error}");
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        () = ctrl_c => {}
        () = platform_signal() => {}
    }
}

#[cfg(unix)]
async fn platform_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut term) => {
            term.recv().await;
        }
        Err(error) => {
            tracing::error!("cannot listen for SIGTERM: {error}");
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(windows)]
async fn platform_signal() {
    use tokio::signal::windows;
    let (Ok(mut brk), Ok(mut close), Ok(mut shutdown)) =
        (windows::ctrl_break(), windows::ctrl_close(), windows::ctrl_shutdown())
    else {
        tracing::error!("cannot listen for the console's stop events");
        return std::future::pending::<()>().await;
    };
    tokio::select! {
        _ = brk.recv() => {}
        _ = close.recv() => {}
        _ = shutdown.recv() => {}
    }
}

#[cfg(not(any(unix, windows)))]
async fn platform_signal() {
    std::future::pending::<()>().await;
}
