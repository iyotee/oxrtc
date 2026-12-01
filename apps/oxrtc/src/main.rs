//! `oxrtc -config <path>`: the media gateway.
//!
//! Exit codes: 0 after a signal-driven stop, 1 when the server cannot start
//! (configuration, a port in use), 2 for a usage error, the code
//! `POST /api/exit?code=` gave (0 to 125) when the API asked for it.
#![forbid(unsafe_code)]

use std::process::ExitCode;
use std::time::Duration;

use oxrtc::cli::{self, Command};
use oxrtc::logging;
use oxrtc::{VERSION, supervisor};
use oxrtc_core::CancellationToken;

fn main() -> ExitCode {
    let args: Result<Vec<String>, _> = std::env::args_os().skip(1).map(|a| a.into_string()).collect();
    let Ok(args) = args else {
        eprintln!("oxrtc: an argument is not valid UTF-8\n{}", cli::USAGE);
        return ExitCode::from(2);
    };
    let path = match cli::parse(args) {
        Ok(Command::Version) => {
            println!("{}", cli::version_line(VERSION));
            return ExitCode::SUCCESS;
        }
        Ok(Command::Run(path)) => path,
        Ok(Command::Service(command)) => return service(command),
        Err(error) => {
            eprintln!("oxrtc: {error}\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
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
        ExitCode::from(supervisor::serve(&path, &logs, stop, || {}).await)
    });
    // Nothing left to wait for once the servers are down; with the 4 s task
    // deadline the stop stays inside the 5 s openIVR gives before a kill.
    runtime.shutdown_timeout(Duration::from_millis(500));
    code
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
