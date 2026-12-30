//! oxrtc as a Windows service: `oxrtc service install|uninstall|start|stop`
//! for a person, and `oxrtc service run`, which the service control manager
//! starts at boot.
//!
//! Everything here is the control manager's own API through the
//! `windows-service` crate; no shell, no `sc.exe`. The service runs the same
//! [`supervisor::serve`](crate::supervisor::serve) as the console program, and
//! the manager's Stop and Shutdown cancel the token it waits on, so a service
//! stops as a Ctrl+C does: listeners closed, FFmpeg gone, inside 5 seconds. Its
//! log goes to a file (`oxrtc.log` beside the configuration, rotated at 10 MiB)
//! since a service has no console.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use oxrtc_api::config::Layer;
use oxrtc_core::CancellationToken;
use oxrtc_logsink::file::FileSink;
use oxrtc_logsink::sink::Sink;
use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod, ServiceInfo,
    ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

use crate::cli::{Account, ServiceCommand};
use crate::{logging, supervisor};

/// The service's log file rotates at 10 MiB and keeps one older file.
const LOG_LIMIT: u64 = 10 * 1024 * 1024;
const DISPLAY_NAME: &str = "oxrtc media gateway";
const DESCRIPTION: &str =
    "Serves IP cameras to browsers, recorders and Home Assistant over WebRTC, HLS, MSE, RTSP and MP4.";
/// How long the manager is given to start, and to stop, the service.
const WAIT: Duration = Duration::from_secs(30);
/// Windows' error codes this module explains.
const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;
const ERROR_FAILED_SERVICE_CONTROLLER_CONNECT: i32 = 1063;
const ERROR_SERVICE_EXISTS: i32 = 1073;
const ERROR_SERVICE_ALREADY_RUNNING: i32 = 1056;
const ERROR_SERVICE_NOT_ACTIVE: i32 = 1062;

/// What the manager's callback needs, which its signature cannot carry.
struct Run {
    name: String,
    config: PathBuf,
    log: Option<PathBuf>,
}

static RUN: OnceLock<Run> = OnceLock::new();

define_windows_service!(ffi_service_main, service_main);

/// The command a person typed, or the manager's `run`. A failure is said on
/// standard error and is exit code 1.
pub fn main(command: ServiceCommand) -> ExitCode {
    let done = match command {
        ServiceCommand::Install { name, config, account, log } => install(&name, &config, account, log.as_deref()),
        ServiceCommand::Uninstall { name } => uninstall(&name),
        ServiceCommand::Start { name } => start(&name),
        ServiceCommand::Stop { name } => stop(&name),
        ServiceCommand::Run { name, config, log } => run(name, config, log),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("oxrtc: {message}");
            ExitCode::FAILURE
        }
    }
}

/// A `windows_service` error in words: the Windows error behind it by number.
fn explain(what: &str, error: &windows_service::Error) -> String {
    let code = match error {
        windows_service::Error::Winapi(io) => io.raw_os_error(),
        _ => None,
    };
    let hint = match code {
        Some(ERROR_ACCESS_DENIED) => " (access denied: run this from a prompt opened as an administrator)",
        Some(ERROR_SERVICE_DOES_NOT_EXIST) => " (there is no such service; `oxrtc service install` makes it)",
        Some(ERROR_SERVICE_EXISTS) => " (already installed; `oxrtc service uninstall` first, or another -name)",
        Some(ERROR_SERVICE_ALREADY_RUNNING) => " (already running)",
        Some(ERROR_SERVICE_NOT_ACTIVE) => " (not running)",
        _ => "",
    };
    // The error's own Display says only "IO error in winapi call".
    let detail = match error {
        windows_service::Error::Winapi(io) => io.to_string(),
        other => other.to_string(),
    };
    format!("{what}: {detail}{hint}")
}

fn manager(access: ServiceManagerAccess) -> Result<ServiceManager, String> {
    ServiceManager::local_computer(None::<&str>, access).map_err(|e| explain("cannot reach the service manager", &e))
}

/// A configuration the service can be pointed at: absolute (the service's
/// working directory is System32), a file, and loadable now - a typo is said
/// here, not in the log of a service that will not start.
fn checked_config(config: &Path) -> Result<PathBuf, String> {
    let absolute = std::path::absolute(config).map_err(|e| format!("cannot resolve {}: {e}", config.display()))?;
    match std::fs::metadata(&absolute) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(format!("{} is not a file", absolute.display())),
        Err(error) => return Err(format!("cannot read {}: {error}", absolute.display())),
    }
    oxrtc_api::config::load(&absolute)
        .map_err(|error| format!("{}: {}", absolute.display(), oxrtc_core::spec::redact(&error.to_string())))?;
    Ok(absolute)
}

/// `oxrtc.log` beside the configuration, or the file the operator named.
fn log_path(config: &Path, log: Option<&Path>) -> PathBuf {
    match log {
        Some(log) => std::path::absolute(log).unwrap_or_else(|_| log.to_owned()),
        None => config.with_file_name("oxrtc.log"),
    }
}

fn install(name: &str, config: &Path, account: Account, log: Option<&Path>) -> Result<(), String> {
    let config = checked_config(config)?;
    let log = log_path(&config, log);
    let executable = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
    let mut launch = ["service", "run", "-name", name, "-config"].map(OsString::from).to_vec();
    launch.push(config.clone().into_os_string());
    launch.push(OsString::from("-log"));
    launch.push(log.clone().into_os_string());
    let info = ServiceInfo {
        name: OsString::from(name),
        display_name: OsString::from(DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: executable,
        launch_arguments: launch,
        dependencies: vec![],
        account_name: account.account_name().map(OsString::from),
        account_password: None,
    };
    let manager = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let service = manager
        .create_service(&info, ServiceAccess::QUERY_STATUS | ServiceAccess::CHANGE_CONFIG | ServiceAccess::START)
        .map_err(|e| explain(&format!("cannot install the service {name}"), &e))?;
    service.set_description(DESCRIPTION).map_err(|e| explain("cannot describe the service", &e))?;
    // Started a little after the boot's own services, when the network is up.
    service.set_delayed_auto_start(true).map_err(|e| explain("cannot delay the service's start", &e))?;
    // A crash or a failure to start is retried at 5 s, 5 s, then every 30 s; the
    // count starts again after a day without one.
    let restart =
        |seconds| ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(seconds) };
    service
        .update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86_400)),
            reboot_msg: None,
            command: None,
            actions: Some(vec![restart(5), restart(5), restart(30)]),
        })
        .map_err(|e| explain("cannot set the service's recovery", &e))?;
    service
        .set_failure_actions_on_non_crash_failures(true)
        .map_err(|e| explain("cannot set the service's recovery", &e))?;
    println!("installed {name}: starts at boot, runs as {}", account.account_name().unwrap_or("LocalSystem"));
    println!("  configuration {}", config.display());
    println!("  log           {}", log.display());
    println!(
        "  start it with: oxrtc service start{}",
        if name == crate::cli::SERVICE_NAME { String::new() } else { format!(" -name {name}") }
    );
    if account != Account::LocalSystem {
        println!(
            "  {} must be able to read the configuration and to write the log: keep both in a directory such as C:\\ProgramData\\oxrtc",
            account.account_name().unwrap_or_default()
        );
    }
    Ok(())
}

fn wait_for(service: &Service, wanted: ServiceState, what: &str) -> Result<(), String> {
    let started = Instant::now();
    loop {
        let state = service.query_status().map_err(|e| explain("cannot ask the service's state", &e))?.current_state;
        if state == wanted {
            return Ok(());
        }
        if started.elapsed() > WAIT {
            return Err(format!("the service did not {what} within {} s (state {state:?})", WAIT.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn start(name: &str) -> Result<(), String> {
    let manager = manager(ServiceManagerAccess::CONNECT)?;
    let service = manager
        .open_service(name, ServiceAccess::START | ServiceAccess::QUERY_STATUS)
        .map_err(|e| explain(&format!("cannot open the service {name}"), &e))?;
    service.start::<OsString>(&[]).map_err(|e| explain(&format!("cannot start {name}"), &e))?;
    wait_for(&service, ServiceState::Running, "start")?;
    println!("{name} is running");
    Ok(())
}

fn stop(name: &str) -> Result<(), String> {
    let manager = manager(ServiceManagerAccess::CONNECT)?;
    let service = manager
        .open_service(name, ServiceAccess::STOP | ServiceAccess::QUERY_STATUS)
        .map_err(|e| explain(&format!("cannot open the service {name}"), &e))?;
    service.stop().map_err(|e| explain(&format!("cannot stop {name}"), &e))?;
    wait_for(&service, ServiceState::Stopped, "stop")?;
    println!("{name} is stopped");
    Ok(())
}

fn uninstall(name: &str) -> Result<(), String> {
    let manager = manager(ServiceManagerAccess::CONNECT)?;
    let service = manager
        .open_service(name, ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS)
        .map_err(|e| explain(&format!("cannot open the service {name}"), &e))?;
    // Marked for deletion at once, gone when it has stopped and no handle is left.
    service.delete().map_err(|e| explain(&format!("cannot remove {name}"), &e))?;
    let state = service.query_status().map_err(|e| explain("cannot ask the service's state", &e))?.current_state;
    if state != ServiceState::Stopped {
        service.stop().map_err(|e| explain(&format!("cannot stop {name}"), &e))?;
        wait_for(&service, ServiceState::Stopped, "stop")?;
    }
    println!("{name} is removed");
    Ok(())
}

/// The manager's entry: hand the dispatcher this process's one service.
fn run(name: String, config: PathBuf, log: Option<PathBuf>) -> Result<(), String> {
    let service_name = name.clone();
    if RUN.set(Run { name, config, log }).is_err() {
        return Err("the service is already running in this process".to_owned());
    }
    service_dispatcher::start(service_name, ffi_service_main).map_err(|error| {
        let started_by_hand = matches!(&error, windows_service::Error::Winapi(io)
            if io.raw_os_error() == Some(ERROR_FAILED_SERVICE_CONTROLLER_CONNECT));
        if started_by_hand {
            "`service run` is what the Windows service manager starts; from a console, run `oxrtc -config <file>`, \
             or `oxrtc service start` for the installed service"
                .to_owned()
        } else {
            explain("the service dispatcher", &error)
        }
    })
}

fn service_main(_arguments: Vec<OsString>) {
    // The manager has nowhere to show an error: it goes to the log, and to a
    // stopped service with a non-zero code (reported inside `serve`).
    if let Some(run) = RUN.get() {
        serve(run);
    }
}

fn status(
    state: ServiceState,
    accepted: ServiceControlAccept,
    exit: ServiceExitCode,
    wait_hint: Duration,
) -> ServiceStatus {
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accepted,
        exit_code: exit,
        checkpoint: 0,
        wait_hint,
        process_id: None,
    }
}

fn serve(run: &Run) {
    let stop = CancellationToken::new();
    let on_control = stop.clone();
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            on_control.cancel();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let Ok(handle) = service_control_handler::register(&run.name, handler) else { return };
    let report = |state, accepted, exit, hint| {
        let _ = handle.set_service_status(status(state, accepted, exit, hint));
    };
    report(ServiceState::StartPending, ServiceControlAccept::empty(), ServiceExitCode::Win32(0), WAIT);
    let stopped = |code: u8| {
        let exit =
            if code == 0 { ServiceExitCode::Win32(0) } else { ServiceExitCode::ServiceSpecific(u32::from(code)) };
        report(ServiceState::Stopped, ServiceControlAccept::empty(), exit, Duration::default());
    };
    // From System32 a relative path of the configuration would name the system's
    // directory: work beside the configuration, as the operator expects.
    if let Some(directory) = crate::cli_service::working_directory(&run.config) {
        let _ = std::env::set_current_dir(directory);
    }
    let log = log_path(&run.config, run.log.as_deref());
    // Opened again if a reload leaves `stdout` and comes back to it: the
    // service's standard output is this file, not the console it lacks.
    let standard = move || FileSink::open(&log, LOG_LIMIT, 1).map(|file| Box::new(file) as Box<dyn Sink>);
    let Ok(logs) = logging::init_to(Box::new(standard)) else { return stopped(1) };
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread().enable_all().build() else {
        tracing::error!("cannot start the runtime");
        return stopped(1);
    };
    let code = runtime.block_on(supervisor::serve(&[Layer::File(run.config.clone())], &logs, stop, || {
        report(
            ServiceState::Running,
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            ServiceExitCode::Win32(0),
            Duration::default(),
        );
    }));
    runtime.shutdown_timeout(Duration::from_millis(500));
    // The last lines out before the manager sees the process go.
    drop(logs);
    stopped(code);
}
